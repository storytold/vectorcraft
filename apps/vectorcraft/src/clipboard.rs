//! The system clipboard with every format Copy offers and Paste reads (`Services::clipboard`):
//! craft's [`SystemClipboard`], with files copied in a file manager read as art, and on Windows
//! the paste that reads the offer the user pasted.
//!
//! - Copy offers text, SVG, PDF and PNG together on every platform, and on Windows an enhanced
//!   metafile (`CF_ENHMETAFILE`), legacy editable paths for simple selections and an opaque bitmap beside them; Windows names PDF both
//!   `Portable Document Format` and `application/pdf`.
//! - Paste reads text, SVG, PDF, EPS, a bitmap (a PNG as its bytes, any other bitmap as pixels)
//!   and, on Windows, an enhanced metafile, and FreeHand's own data and legacy `.ai` paths under
//!   the names registered for them ([`vectorcraft_ui_egui::sysclip::register_formats`]).
//!   Files copied in a file manager paste first, as the first one that is art (SVG, PDF, EPS, a
//!   metafile, a DXF or DWG drawing, an HP-GL plot file or a bitmap), told from its first bytes; a
//!   file of more than 64 MiB is skipped before it is read.
//! - Windows: a paste the user gives captures the clipboard's offer (its sequence, owner and
//!   formats) and reads it on the thread that runs its work, so an app that renders its data only
//!   when asked for it keeps that thread waiting, not the window. The paste fails when another
//!   copy replaces that offer, and skips the system clipboard when it still holds the app's own
//!   write. The offer check and the paste's reads happen in one opening of the clipboard, so no
//!   other copy lands between them. The app's clipboard opens take turns, so one thread's open is
//!   never ended by another's.
//!   A paste into a text field reads its text the same way, and a copy from one goes through the
//!   eframe fork ([`publish_editor_clipboard`]).
//! - macOS and Linux: a paste the user gives captures the clipboard's offer too, and fails when
//!   another copy with other text replaced it before its work was done ([`offer_capture`]).

#[cfg(unix)]
use std::cell::Cell;
use std::io::Read;
use std::path::{Path, PathBuf};

#[cfg(all(unix, not(target_os = "macos")))]
use craft::platform::clipboard::TryLaterReadWithText;
use craft::platform::clipboard::{
    ClipboardBackend, ClipboardError, ClipboardImage, Flavor, LaterRead, ProcessWide, SystemClipboard, TryLaterRead, URI_LIST,
};
use vectorcraft_engine::cmd::clipboard::{BITMAP, COPIES, FILE_HEAD, Flavour, PNG, TEXT, file_flavour};
use vectorcraft_engine::file_access::{check_read, check_read_opened};
use vectorcraft_ui_egui::OpenedFile;
use vectorcraft_ui_egui::sysclip::{CLIPBOARD_LIMITS, FORMATS_ONLY};
#[cfg(unix)]
use vectorcraft_ui_egui::sysclip::{CaptureOffer, OfferState};
#[cfg(windows)]
use vectorcraft_ui_egui::sysclip::{ClipboardReadError, DeferredClipboardRead};

/// Does this platform's system clipboard carry enhanced metafiles, so Copy offers one
/// ([`Session::clipboard_metafile`](vectorcraft_engine::Session::clipboard_metafile))? Windows only.
pub const CARRIES_METAFILES: bool = cfg!(windows);

/// This platform's system clipboard. On Linux, `window`'s Wayland connection carries the clipboard
/// where the compositor has no data-control protocol (GNOME, a Flatpak there).
pub fn system_clipboard(window: Option<std::sync::Arc<winit::window::Window>>) -> Box<dyn ClipboardBackend> {
    Box::new(Clipboard::new(SystemClipboard::new().decoder(decode_png).with_wayland_display(window)))
}

#[cfg(unix)]
thread_local! {
    /// Whether the last deferred read on this thread took a copied file ([`OfferState::File`]).
    static TOOK_FILE: Cell<bool> = const { Cell::new(false) };
}

/// Captures the clipboard's offer as a paste is given (`Services::clipboard_offer`). On Linux,
/// tracks offers on `window`'s Wayland connection when it has one. A paste given before the first
/// offer is seen captures nothing.
#[cfg(unix)]
pub(crate) fn offer_capture(window: Option<std::sync::Arc<winit::window::Window>>) -> CaptureOffer {
    let mut tracker = SystemClipboard::new().with_wayland_display(window);
    tracker.track_offers();
    Box::new(move || {
        let offer = tracker.capture_offer()?;
        Some(Box::new(move || {
            if TOOK_FILE.replace(false) {
                return OfferState::File;
            }
            let mut system = SystemClipboard::new();
            let replaced = matches!(system.read_files_from(&offer, MAX_URIS), Err(ClipboardError::Changed));
            offer_state(replaced, &mut system)
        }))
    })
}

/// What became of an offer that was `replaced` or not, with the text now on `system`. An app can take
/// its copy off the clipboard once it is read: a clipboard that holds nothing has no other copy.
#[cfg(unix)]
fn offer_state(replaced: bool, system: &mut impl ClipboardBackend) -> OfferState {
    if !replaced || system.formats().is_empty() {
        return OfferState::Kept;
    }
    OfferState::Replaced(system.read(&[TEXT], CLIPBOARD_LIMITS.text_bytes).ok().flatten().map(|text| text.data))
}

/// The macOS general pasteboard's change count (`Services::clipboard_changes`).
#[cfg(target_os = "macos")]
pub(crate) use mac::change_count;
#[cfg(windows)]
pub(crate) use win::{
    capture_native_offer, capture_offer, prepare_shortcut_paste, publish_editor_clipboard, publish_editor_clipboard_owner, shortcut_text,
};
#[cfg(windows)]
pub use win::{check_clipboard, prepare_paste};

/// The pixels of a PNG Copy or a drag into another app offers, from which the platform's bitmap formats
/// are made.
pub(crate) fn decode_png(png: &[u8]) -> Option<ClipboardImage> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
    Some(ClipboardImage { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

/// `system` with files copied in a file manager read as art ([`copied_file`]). On Windows each
/// call holds the app's clipboard lock (`win::locked`).
pub(crate) struct Clipboard<B = SystemClipboard> {
    system: B,
    /// Whether calls take the app's clipboard lock: the system clipboard's do; a test's fake, which
    /// opens no clipboard, takes none.
    #[cfg(windows)]
    serialized: bool,
}

impl<B: ClipboardBackend> Clipboard<B> {
    fn new(system: B) -> Self {
        Self {
            system,
            #[cfg(windows)]
            serialized: true,
        }
    }

    /// `call` on the system clipboard.
    fn system<T>(&mut self, call: impl FnOnce(&mut B) -> Result<T, ClipboardError>) -> Result<T, ClipboardError> {
        #[cfg(windows)]
        if self.serialized {
            return win::locked(|| call(&mut self.system));
        }
        call(&mut self.system)
    }

    /// `work` run where it does not overlap the app's other clipboard opens: on Windows it waits
    /// for the clipboard lock.
    fn serialized(&self, work: TryLaterRead) -> TryLaterRead {
        #[cfg(windows)]
        if self.serialized {
            return Box::new(move || win::locked_wait(work));
        }
        work
    }
}

impl<B: ClipboardBackend> ClipboardBackend for Clipboard<B> {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        #[cfg(windows)]
        return win::write(&mut self.system, flavors);
        #[cfg(not(windows))]
        self.system.write(flavors)
    }

    fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        let (paths, file_error) = copied_paths(mimes, || self.system(|s| s.read_files(MAX_URIS)))?;
        if let Some(f) = copied_file(paths, mimes) {
            return bounded(f, limit).map(Some);
        }
        let asked = asked(mimes);
        let read = self.system(|s| s.read(&asked, read_limit(&asked, limit)));
        after_files(read.and_then(|f| f.map(|f| within_limit(f, limit)).transpose()), file_error)
    }

    fn read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<LaterRead>, ClipboardError> {
        let Some(work) = self.try_read_later(mimes, limit)? else { return Ok(None) };
        Ok(Some(Box::new(move || {
            work().unwrap_or_else(|error| {
                log::warn!("clipboard read failed: {error}");
                None
            })
        })))
    }

    /// The copied files' list is read here; the files themselves are read by the work that comes
    /// back, before the clipboard's formats.
    fn try_read_later(&mut self, mimes: &[&str], limit: u64) -> Result<Option<TryLaterRead>, ClipboardError> {
        let (paths, file_error) = copied_paths(mimes, || self.system(|s| s.read_files(MAX_URIS)))?;
        let asked = asked(mimes);
        let rest = self.system(|s| s.try_read_later(&asked, read_limit(&asked, limit))).map(|work| {
            work.map(|work| -> TryLaterRead { Box::new(move || work().and_then(|f| f.map(|f| within_limit(f, limit)).transpose())) })
                .map(|work| self.serialized(work))
        });
        if paths.is_empty() {
            let rest = after_files(rest, file_error.clone())?;
            return Ok(rest.map(|work| -> TryLaterRead {
                Box::new(move || {
                    #[cfg(unix)]
                    TOOK_FILE.set(false);
                    after_files(work(), file_error)
                })
            }));
        }
        let mimes: Vec<String> = mimes.iter().map(|&m| m.to_owned()).collect();
        Ok(Some(Box::new(move || {
            #[cfg(unix)]
            TOOK_FILE.set(false);
            let mimes: Vec<&str> = mimes.iter().map(String::as_str).collect();
            if let Some(f) = copied_file(paths, &mimes) {
                #[cfg(unix)]
                TOOK_FILE.set(true);
                return bounded(f, limit).map(Some);
            }
            after_files(rest.and_then(|work| work.map_or(Ok(None), |work| work())), file_error)
        })))
    }

    /// The bitmap that replaces a picture's address, with the text seen after it arrived; copied
    /// files are not asked for.
    #[cfg(all(unix, not(target_os = "macos")))]
    fn try_read_later_with_text(&mut self, mimes: &[&str], limit: u64, text_limit: u64) -> Result<Option<TryLaterReadWithText>, ClipboardError> {
        self.system(|s| s.try_read_later_with_text(&asked(mimes), limit, text_limit))
    }

    fn read_image(&mut self, limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        self.system(|s| s.read_image(limit))
    }

    fn read_files(&mut self, limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        self.system(|s| s.read_files(limit))
    }

    /// Whether the clipboard holds one of `mimes`, or copied files when one of them is not text. On
    /// Windows only the formats' names are looked up; the clipboard is not opened.
    fn has(&mut self, mimes: &[&str]) -> bool {
        #[cfg(windows)]
        return win::has(mimes);
        #[cfg(not(windows))]
        {
            self.system.has(mimes) || (takes_files(mimes) && self.system.has(&[URI_LIST]))
        }
    }

    fn has_in_background(&mut self, mimes: &[&str]) -> bool {
        #[cfg(windows)]
        return win::has(mimes);
        #[cfg(not(windows))]
        {
            self.system.has_in_background(mimes) || (takes_files(mimes) && self.system.has_in_background(&[URI_LIST]))
        }
    }

    fn readable_any_time(&self) -> bool {
        self.system.readable_any_time()
    }

    fn offer(&mut self, flavors: Vec<Flavor>) {
        self.system.offer(flavors);
    }

    fn formats(&mut self) -> Vec<String> {
        self.system(|s| Ok(s.formats())).unwrap_or_default()
    }

    fn owns(&mut self) -> Option<bool> {
        self.system(|s| Ok(s.owns())).ok().flatten()
    }

    /// On Windows the wrapper itself, so `holds_write`, which opens the clipboard, holds the lock.
    fn process_wide(&mut self) -> Option<&mut dyn ProcessWide> {
        #[cfg(windows)]
        if self.serialized {
            return self.system.process_wide().is_some().then_some(self as &mut dyn ProcessWide);
        }
        self.system.process_wide()
    }

    fn written_image_signature(&self) -> Option<u64> {
        self.system.written_image_signature()
    }

    fn take_arrived(&mut self) -> bool {
        self.system.take_arrived()
    }
}

/// The system clipboard's numbered writes, with `holds_write` under the clipboard lock.
#[cfg(windows)]
impl<B: ClipboardBackend> ProcessWide for Clipboard<B> {
    // The number is the process's own count of its writes; reading it opens no clipboard, so a busy lock can't lose it.
    fn written_serial(&mut self) -> u64 {
        self.system.process_wide().map_or(0, |p| p.written_serial())
    }

    fn holds_write(&mut self, serial: u64) -> Option<bool> {
        self.system(|s| Ok(s.process_wide().and_then(|p| p.holds_write(serial)))).ok().flatten()
    }
}

/// `mimes` with a PNG asked for before any bitmap, so a PNG comes as its bytes rather than as
/// decoded pixels, and without [`FORMATS_ONLY`].
fn asked<'a>(mimes: &[&'a str]) -> Vec<&'a str> {
    let mut asked = Vec::with_capacity(mimes.len() + 1);
    for &mime in mimes.iter().filter(|m| **m != FORMATS_ONLY) {
        if mime == BITMAP && !mimes.contains(&PNG) && !asked.contains(&PNG) {
            asked.push(PNG);
        }
        asked.push(mime);
    }
    asked
}

/// `f` as the platform's flavour, unless it is more than `limit` bytes.
fn bounded(f: Flavour, limit: u64) -> Result<Flavor, ClipboardError> {
    if f.data.len() as u64 > limit {
        return Err(ClipboardError::TooLarge { limit });
    }
    Ok(Flavor::new(f.mime, f.data))
}

/// The most bytes a paste takes from another app (untrusted data), VectorCraft's own limit: a larger
/// copied file is skipped, and a larger format of the clipboard's fails to read (a bitmap's pixels
/// and a copy have their own limits: [`foreign_limit`]).
const MAX_BYTES: usize = 64 << 20;

/// The most bytes a paste takes of a format `mime` from another app: for a copy ([`COPIES`]) what
/// Copy writes of one ([`CLIPBOARD_LIMITS`]), for a bitmap `bitmap`, for any other [`MAX_BYTES`].
fn foreign_limit(mime: &str, bitmap: u64) -> u64 {
    if COPIES.contains(&mime) {
        CLIPBOARD_LIMITS.app_bytes
    } else if mime == BITMAP || mime == PNG {
        bitmap
    } else {
        MAX_BYTES as u64
    }
}

/// The limit a read of the first of `mimes` runs under, given the caller's `limit`: the largest of
/// their [`foreign_limit`]s, a bitmap's the caller's. The format read is then held to its own
/// ([`within_limit`]).
fn read_limit(mimes: &[&str], limit: u64) -> u64 {
    mimes.iter().map(|mime| foreign_limit(mime, limit).min(limit)).max().unwrap_or(0)
}

/// `f`, unless it is more than its [`foreign_limit`] under the caller's `limit`.
fn within_limit(f: Flavor, limit: u64) -> Result<Flavor, ClipboardError> {
    let limit = foreign_limit(&f.mime, limit).min(limit);
    if f.data.len() as u64 > limit {
        return Err(ClipboardError::TooLarge { limit });
    }
    Ok(f)
}

/// The most files a copied file list may name, VectorCraft's own limit: a longer list (untrusted
/// data) names none.
const MAX_URIS: usize = 1024;

/// Whether a paste of one of `mimes` can take a copied file: one of them is neither text, nor a
/// copy ([`COPIES`]), which no file is, nor the list of the files itself ([`URI_LIST`]), and none is
/// [`FORMATS_ONLY`].
fn takes_files(mimes: &[&str]) -> bool {
    !mimes.contains(&FORMATS_ONLY) && mimes.iter().any(|&m| m != TEXT && m != URI_LIST && !COPIES.contains(&m))
}

/// The copied files `list` reads when a paste of `mimes` can take one ([`takes_files`]), with the
/// error of a list that can't be read beside them, which a paste reports only when it reads
/// nothing else ([`after_files`]). A list of more than [`MAX_URIS`] files names none. A busy
/// clipboard is the error.
fn copied_paths(
    mimes: &[&str],
    list: impl FnOnce() -> Result<Option<Vec<PathBuf>>, ClipboardError>,
) -> Result<(Vec<PathBuf>, Option<ClipboardError>), ClipboardError> {
    if !takes_files(mimes) {
        return Ok((vec![], None));
    }
    match list() {
        Ok(paths) => Ok((paths.unwrap_or_default(), None)),
        Err(ClipboardError::TooManyFiles { .. }) => Ok((vec![], None)),
        Err(ClipboardError::Busy) => Err(ClipboardError::Busy),
        Err(error) => Ok((vec![], Some(error))),
    }
}

/// What a paste reads after the copied files: `read`, else `file_error` when `read` reads nothing
/// or fails. A busy clipboard stays the error.
fn after_files<T>(read: Result<Option<T>, ClipboardError>, file_error: Option<ClipboardError>) -> Result<Option<T>, ClipboardError> {
    match (read, file_error) {
        (Err(ClipboardError::Busy), _) => Err(ClipboardError::Busy),
        (Ok(None) | Err(_), Some(error)) => Err(error),
        (read, _) => read,
    }
}

/// The first of `paths` (files copied in a file manager) that pastes as one of `mimes`, read
/// whole, at most [`MAX_BYTES`]. Only its first bytes are read to tell, so other files cost little.
fn copied_file(paths: Vec<PathBuf>, mimes: &[&str]) -> Option<Flavour> {
    copied_file_within(paths, mimes, MAX_BYTES)
}

/// [`copied_file`] with a file of more than `limit` bytes skipped.
fn copied_file_within(paths: Vec<PathBuf>, mimes: &[&str], limit: usize) -> Option<Flavour> {
    if paths.len() > MAX_URIS {
        return None;
    }
    paths.into_iter().find_map(|path| {
        // text/uri-list lines end in CRLF (RFC 2483); a reader that splits them on LF leaves the CR.
        let path = match path.to_str() {
            Some(p) if p.ends_with('\r') => PathBuf::from(p.trim_end_matches('\r')),
            _ => path,
        };
        // A paste sent by automation reads only what its roots allow.
        if check_read(&path).is_err() {
            log::debug!("clipboard: looking up a copied file failed: refused by the file access rules");
            return None;
        }
        // A device or pipe may never end: only a regular file is read whole.
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return None,
            Err(e) => {
                log::debug!("clipboard: looking up a copied file failed: {:?}", e.kind());
                return None;
            }
        }
        match std::fs::File::open(&path) {
            Ok(file) => read_copied_file(file, &path, mimes, limit),
            Err(e) => {
                log::debug!("clipboard: opening a copied file failed: {:?}", e.kind());
                None
            }
        }
    })
}

/// [`copied_file_within`] for one file, opened by `path`. The file opened may not be the one looked at: its
/// kind and size, and whether a paste sent by automation may read it, are checked before any read.
fn read_copied_file(file: std::fs::File, path: &Path, mimes: &[&str], limit: usize) -> Option<Flavour> {
    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(e) => {
            log::debug!("clipboard: reading a copied file's size failed: {:?}", e.kind());
            return None;
        }
    };
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut opened = OpenedFile::new(file, path);
    if check_read_opened(opened.real.as_deref()).is_err() {
        log::debug!("clipboard: reading a copied file failed: refused by the file access rules");
        return None;
    }
    let mut head = Vec::with_capacity(FILE_HEAD);
    if let Err(e) = (&mut opened.reader).take(FILE_HEAD as u64).read_to_end(&mut head) {
        log::debug!("clipboard: reading a copied file failed: {:?}", e.kind());
        return None;
    }
    let mime = file_flavour(&path.to_string_lossy(), &head, mimes)?;
    let data = read_rest(opened.reader, head, limit)?;
    (!data.is_empty()).then_some(Flavour { mime, data })
}

/// `data` (the first bytes read of `file`) followed by the rest of `file`, or `None` when they come
/// to more than `limit` bytes, as when the file grew after its size was checked. At most one byte
/// past `limit` is read.
fn read_rest(file: impl Read, mut data: Vec<u8>, limit: usize) -> Option<Vec<u8>> {
    let more = (limit + 1).saturating_sub(data.len());
    if let Err(e) = file.take(more as u64).read_to_end(&mut data) {
        log::debug!("clipboard: reading a copied file failed: {:?}", e.kind());
        return None;
    }
    (data.len() <= limit).then_some(data)
}

/// What `read` gives for the first of `formats` it reads, trying each in turn: a format whose read
/// fails does not stop the others, and its error comes back only when none of them reads.
/// `Ok(None)` when none is there.
#[cfg(any(windows, test))]
fn first_read<M, T, E>(formats: impl IntoIterator<Item = M>, mut read: impl FnMut(M) -> Result<Option<T>, E>) -> Result<Option<T>, E> {
    let mut first_error = None;
    for format in formats {
        match read(format) {
            Ok(Some(data)) => return Ok(Some(data)),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    first_error.map_or(Ok(None), Err)
}

#[cfg(any(windows, test))]
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ClipboardStamp {
    pub(crate) sequence: u32,
    pub(crate) owner: Option<usize>,
    pub(crate) formats: Option<Vec<u32>>,
}

/// Matches the captured owner, format list when available, and sequence. We also accept sequence
/// advances observed while we held the clipboard lock for a read. An advance outside those reads
/// can mean either that another reader requested a delayed format or that the owner copied again.
/// In either case the user must retry the paste.
#[cfg(any(windows, test))]
pub(crate) fn same_offer(copied: &ClipboardStamp, current: &ClipboardStamp, rendered: Option<&(ClipboardStamp, u32)>) -> bool {
    copied.sequence != 0
        && current.sequence != 0
        && copied.owner == current.owner
        && copied.formats.as_ref().is_none_or(|formats| current.formats.as_ref() == Some(formats))
        && (copied.sequence == current.sequence
            || rendered.is_some_and(|(first, last)| {
                first.owner == current.owner
                    && first.formats == current.formats
                    && *last == current.sequence
                    && copied.sequence.wrapping_sub(first.sequence) <= last.wrapping_sub(first.sequence)
            }))
}

/// Takes the clipboard lock with `lock`, then opens the system clipboard with `open`, retrying
/// both within one 50 ms budget; a `snapshot` tries each once.
#[cfg(any(windows, test))]
fn open_ui_clipboard<L, C>(
    snapshot: bool,
    mut lock: impl FnMut() -> Option<L>,
    mut open: impl FnMut() -> Option<C>,
    mut now: impl FnMut() -> std::time::Duration,
    mut pause: impl FnMut(std::time::Duration),
) -> Result<(L, C), ClipboardError> {
    let end = now() + std::time::Duration::from_millis(50);
    let mut retry = |attempt: &mut dyn FnMut() -> bool| {
        loop {
            if !snapshot && now() >= end {
                return Err(ClipboardError::Busy);
            }
            if attempt() {
                return Ok(());
            }
            let remaining = end.saturating_sub(now());
            if snapshot || remaining.is_zero() {
                return Err(ClipboardError::Busy);
            }
            pause(remaining.min(std::time::Duration::from_millis(5)));
        }
    };
    let mut guard = None;
    retry(&mut || {
        guard = lock();
        guard.is_some()
    })?;
    let mut clipboard = None;
    retry(&mut || {
        clipboard = open();
        clipboard.is_some()
    })?;
    guard.zip(clipboard).ok_or(ClipboardError::Busy)
}

/// A text field's copied image as the PNG and `CF_DIBV5` the eframe fork's copy publishes.
#[cfg(any(windows, test))]
fn editor_image_formats(image: &egui::ColorImage) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    const FILE_HEADER: usize = 14;
    const V4_HEADER: usize = 108;
    const V5_HEADER: usize = 124;
    const LCS_GM_IMAGES: u32 = 4;

    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid clipboard image dimensions or pixel count");
    let [width, height] = image.size;
    let width = i32::try_from(width).map_err(|_| invalid())?.unsigned_abs();
    let height = i32::try_from(height).map_err(|_| invalid())?.unsigned_abs();
    let pixel_count = width.checked_mul(height).filter(|&count| count > 0).ok_or_else(invalid)?;
    let byte_count = pixel_count.checked_mul(4).filter(|&bytes| bytes <= u32::MAX - (FILE_HEADER + V5_HEADER) as u32).ok_or_else(invalid)? as usize;
    if image.pixels.len() != pixel_count as usize {
        return Err(invalid());
    }
    let mut rgba = Vec::with_capacity(byte_count);
    for pixel in &image.pixels {
        rgba.extend_from_slice(&pixel.to_srgba_unmultiplied());
    }
    let rgba = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(invalid)?;
    let mut png = Vec::new();
    rgba.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|_| std::io::Error::other("Could not encode clipboard PNG"))?;
    let mut bmp = Vec::new();
    image::codecs::bmp::BmpEncoder::new(&mut bmp)
        .encode(rgba.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .map_err(std::io::Error::other)?;
    let (header, pixels) = bmp.get(FILE_HEADER..).and_then(|dib| dib.split_at_checked(V4_HEADER)).ok_or_else(invalid)?;
    if header[..4] != (V4_HEADER as u32).to_le_bytes() || pixels.len() != byte_count {
        return Err(std::io::Error::other("Unexpected clipboard BMP layout"));
    }
    let mut dib = Vec::with_capacity(V5_HEADER + byte_count);
    dib.extend_from_slice(&(V5_HEADER as u32).to_le_bytes());
    dib.extend_from_slice(&header[4..]);
    dib.extend_from_slice(&LCS_GM_IMAGES.to_le_bytes());
    dib.resize(V5_HEADER, 0);
    dib.extend_from_slice(pixels);
    Ok((png, dib))
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::num::NonZeroU32;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

    use clipboard_win::{formats, options::NoClear, raw};
    use craft::platform::clipboard::{CRAFT_OBJECTS, ClipboardSession, EMF, EPS, PDF, SVG, SystemClipboard};
    use eframe::{WindowsClipboardOutput, WindowsClipboardPublication};
    use vectorcraft_ui_egui::sysclip::registered_format;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::{
        BITMAP, ClipboardBackend, ClipboardError, ClipboardReadError, ClipboardStamp, DeferredClipboardRead, Flavor, MAX_BYTES, MAX_URIS, PNG, TEXT,
        TryLaterRead, after_files, asked, bounded, copied_file, copied_paths, first_read, foreign_limit, open_ui_clipboard, same_offer, takes_files,
    };

    /// The most bytes of pixels a paste takes from a bitmap the clipboard holds, VectorCraft's own
    /// limit: an 8192 × 8192 RGBA picture.
    const MAX_BITMAP_BYTES: u64 = 4 * 8192 * 8192;

    /// The device-independent bitmaps. Each is there whenever the other or a `CF_BITMAP` is: the
    /// system converts between them.
    const DIBS: [u32; 2] = [formats::CF_DIBV5, formats::CF_DIB];

    /// The first offer a paste's reads saw advance (an owner's delayed rendering) and the last
    /// sequence they saw.
    type Rendered = Option<(ClipboardStamp, u32)>;

    /// Serializes the app's clipboard opens because a second thread's open and close end the
    /// first thread's open.
    static CLIPBOARD_LOCK: Mutex<Rendered> = Mutex::new(None);

    fn sequence() -> u32 {
        raw::seq_num().map_or(0, NonZeroU32::get)
    }

    fn stamp(formats: Option<Vec<u32>>) -> ClipboardStamp {
        ClipboardStamp { sequence: sequence(), owner: raw::get_owner().map(|owner| owner.as_ptr().addr()), formats }
    }

    fn open_stamp() -> ClipboardStamp {
        let formats: Vec<_> = raw::EnumFormats::new().collect();
        stamp((raw::count_formats() == Some(formats.len())).then_some(formats))
    }

    pub(crate) fn capture_native_offer() -> ClipboardStamp {
        stamp(None)
    }

    pub(crate) fn publish_editor_clipboard(
        window: &winit::window::Window,
        output: WindowsClipboardOutput<'_>,
    ) -> io::Result<WindowsClipboardPublication> {
        let handle = window.window_handle().map_err(io::Error::other)?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err(io::Error::other("Missing Windows clipboard owner"));
        };
        publish_editor_clipboard_owner(handle.hwnd.get() as usize, output)
    }

    pub(crate) fn publish_editor_clipboard_owner(owner: usize, output: WindowsClipboardOutput<'_>) -> io::Result<WindowsClipboardPublication> {
        let owner = owner as *mut std::ffi::c_void;
        let write_error = |error: clipboard_win::ErrorCode| io::Error::from_raw_os_error(error.raw_code());
        let open_for_write = || {
            let open = OpenClipboard::with_owner(OpenMode::Try, owner).map_err(|error| io::Error::other(error.to_string()))?;
            raw::empty().map_err(write_error)?;
            Ok::<_, io::Error>(open)
        };
        let _open = match output {
            WindowsClipboardOutput::Text(text) => {
                if text.is_empty() {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, "Clipboard text is empty"));
                }
                let open = open_for_write()?;
                raw::set_string_with(text, NoClear).map_err(write_error)?;
                open
            }
            WindowsClipboardOutput::Image(image) => {
                let (png, dib) = super::editor_image_formats(image)?;
                let png_format = formats_of(PNG).next().ok_or_else(|| io::Error::other("Could not register clipboard PNG format"))?;
                let open = open_for_write()?;
                raw::set_without_clear(png_format, &png).map_err(write_error)?;
                raw::set_without_clear(formats::CF_DIBV5, &dib).map_err(write_error)?;
                open
            }
        };
        let ClipboardStamp { sequence, owner, formats } = open_stamp();
        Ok(WindowsClipboardPublication {
            sequence: NonZeroU32::new(sequence).ok_or_else(|| io::Error::other("Missing clipboard publication sequence"))?,
            owner,
            formats: formats.ok_or_else(|| io::Error::other("Could not list clipboard publication formats"))?,
        })
    }

    /// Captures the offer using metadata and leaves all reads to the paste worker.
    pub fn prepare_paste(mimes: &[&str]) -> Option<DeferredClipboardRead> {
        let (copied, available) = match OpenClipboard::new(OpenMode::Snapshot) {
            Ok(_open) => (open_stamp(), has(mimes)),
            Err(_) => (stamp(None), true),
        };
        prepare_shortcut_paste(Arc::new(copied), available)
    }

    /// Reads the first of `mimes` on the UI thread, busy after about 50 ms (`Services::clipboard_check`).
    /// Like the paste worker's reads, it records a format the other app supplies for it, so a
    /// captured offer stays valid ([`with_unchanged`]).
    pub fn check_clipboard(mimes: &[&str]) -> Result<Option<Flavor>, ClipboardReadError> {
        read_offer(&mut SystemClipboard::new(), mimes, None, OpenMode::Try)
    }

    /// Captures an offer without waiting for the clipboard or requesting data.
    pub(crate) fn capture_offer() -> ClipboardStamp {
        match OpenClipboard::new(OpenMode::Snapshot) {
            Ok(_open) => open_stamp(),
            Err(_) => stamp(None),
        }
    }

    /// Checks a shortcut's captured offer and reads its formats on the paste worker.
    pub(crate) fn prepare_shortcut_paste(copied: Arc<ClipboardStamp>, available: bool) -> Option<DeferredClipboardRead> {
        let mut system = SystemClipboard::new();
        available.then(|| Box::new(move |mimes: &[&str]| read_offer(&mut system, mimes, Some(&*copied), OpenMode::Wait)) as DeferredClipboardRead)
    }

    /// Reads only Unicode text for a keyboard paste into a text editor.
    pub(crate) fn shortcut_text(copied: Option<&ClipboardStamp>) -> Result<Option<String>, ClipboardError> {
        let mut system = SystemClipboard::new();
        let text = with_unchanged(copied, OpenMode::Try, || system.read(&[TEXT], MAX_BYTES as u64)).map_err(ClipboardReadError::into_platform)??;
        Ok(text.and_then(|text| String::from_utf8(text.data).ok()).map(|text| text.replace("\r\n", "\n")).filter(|text| !text.is_empty()))
    }

    /// The first of `mimes` the offer `copied` captured holds: a copied file that is art, else the
    /// first format that reads ([`first_read`]), each at most its [`foreign_limit`]; a PNG or a
    /// bitmap's pixels at most [`MAX_BITMAP_BYTES`], so any image whose pixels fit also pastes from its PNG.
    /// A PNG over its limit is not read again as the bitmap; the DIB beside it is tried within
    /// the same bitmap limit. The file list and the formats are each read in one opening of the clipboard
    /// checked against `copied` ([`with_unchanged`]); the copied files are read from disk between
    /// them, with the clipboard closed.
    fn read_offer(
        system: &mut SystemClipboard,
        mimes: &[&str],
        copied: Option<&ClipboardStamp>,
        mode: OpenMode,
    ) -> Result<Option<Flavor>, ClipboardReadError> {
        let (paths, file_error) =
            if takes_files(mimes) { with_unchanged(copied, mode, || copied_paths(mimes, || system.read_files(MAX_URIS)))?? } else { (vec![], None) };
        if let Some(f) = copied_file(paths, mimes) {
            return Ok(Some(bounded(f, MAX_BYTES as u64)?));
        }
        let limit = |mime: &str| foreign_limit(mime, MAX_BITMAP_BYTES);
        let formats = with_unchanged(copied, mode, || {
            let mut png_too_large = false;
            first_read(asked(mimes), |mime| {
                if mime == BITMAP && png_too_large {
                    return system.read_dib_image(limit(mime)).map(|image| image.map(|image| Flavor::rgba8(&image)));
                }
                let read = system.read(&[mime], limit(mime));
                png_too_large |= mime == PNG && matches!(read, Err(ClipboardError::TooLarge { .. }));
                read
            })
        })?;
        Ok(after_files(formats, file_error)?)
    }

    /// `flavors` written through `system`, with the clipboard lock held.
    pub(super) fn write(system: &mut impl ClipboardBackend, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        let _lock = lock(OpenMode::Try)?;
        system.write(flavors)
    }

    /// `call` with the clipboard lock held, waited for as a UI-thread open waits for it.
    pub(super) fn locked<T>(call: impl FnOnce() -> Result<T, ClipboardError>) -> Result<T, ClipboardError> {
        let _lock = lock(OpenMode::Try)?;
        call()
    }

    /// `work` with the clipboard lock held, waited for as long as it takes.
    pub(super) fn locked_wait(work: TryLaterRead) -> Result<Option<Flavor>, ClipboardError> {
        let _lock = lock(OpenMode::Wait)?;
        work()
    }

    /// How an open takes [`CLIPBOARD_LOCK`].
    #[derive(Clone, Copy)]
    enum OpenMode {
        /// Waits for it: the work of a paste, off the UI thread.
        Wait,
        /// Gives up after about 50 ms, as a failed open does: the UI thread.
        Try,
        /// Tries once without waiting to capture metadata on the UI thread.
        Snapshot,
    }

    fn try_lock() -> Option<MutexGuard<'static, Rendered>> {
        match CLIPBOARD_LOCK.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    /// Takes the lock as `mode` says, then `open` with the number of attempts it may make. `Try`
    /// shares one deadline across both.
    fn lock_and<C>(mode: OpenMode, mut open: impl FnMut(usize) -> Option<C>) -> Result<(MutexGuard<'static, Rendered>, C), ClipboardError> {
        if let OpenMode::Wait = mode {
            let lock = CLIPBOARD_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            let opened = open(10).ok_or(ClipboardError::Busy)?;
            return Ok((lock, opened));
        }
        let start = std::time::Instant::now();
        open_ui_clipboard(matches!(mode, OpenMode::Snapshot), try_lock, || open(0), || start.elapsed(), std::thread::sleep)
    }

    fn lock(mode: OpenMode) -> Result<MutexGuard<'static, Rendered>, ClipboardError> {
        lock_and(mode, |_| Some(())).map(|(lock, ())| lock)
    }

    /// Keeps the lock held until the clipboard's [`ClipboardSession`] ends, with fields dropped in
    /// declaration order.
    struct Session {
        _session: ClipboardSession,
        rendered: MutexGuard<'static, Rendered>,
    }

    /// Keeps the lock held until the clipboard closes, with fields dropped in declaration order.
    struct OpenClipboard {
        _clipboard: clipboard_win::Clipboard,
        _rendered: MutexGuard<'static, Rendered>,
    }

    impl OpenClipboard {
        /// Opens the clipboard with the lock held and releases both when the guard is dropped.
        fn new(mode: OpenMode) -> Result<Self, ClipboardError> {
            Self::with_owner(mode, std::ptr::null_mut())
        }

        fn with_owner(mode: OpenMode, owner: *mut std::ffi::c_void) -> Result<Self, ClipboardError> {
            let (rendered, clipboard) = lock_and(mode, |attempts| clipboard_win::Clipboard::new_attempts_for(owner, attempts).ok())?;
            Ok(Self { _clipboard: clipboard, _rendered: rendered })
        }
    }

    /// Checks the captured offer, then runs `read` with the lock held and the clipboard held open
    /// by a [`ClipboardSession`], so the check and every read of `read` see one clipboard: no other
    /// copy lands between them. Records any sequence advance during the read, with the owner and
    /// formats unchanged (the owner rendering a format it offered when it is read), so the same
    /// paste can read more formats after delayed rendering.
    fn with_unchanged<T>(copied: Option<&ClipboardStamp>, mode: OpenMode, read: impl FnOnce() -> T) -> Result<T, ClipboardReadError> {
        let (rendered, session) = lock_and(mode, |attempts| ClipboardSession::open_attempts(attempts).ok())?;
        let mut open = Session { _session: session, rendered };
        let before = open_stamp();
        if copied.is_some_and(|copied| !same_offer(copied, &before, open.rendered.as_ref())) {
            return Err(ClipboardReadError::OfferChanged);
        }
        let value = read();
        let after = open_stamp();
        let formats_agree = match (&before.formats, &after.formats) {
            (Some(before), Some(after)) => before == after,
            _ => true,
        };
        if before.sequence != 0 && after.sequence != 0 && before.owner == after.owner && formats_agree {
            let first = open
                .rendered
                .take()
                .filter(|(first, last)| first.owner == before.owner && first.formats == before.formats && *last == before.sequence)
                .map_or(before, |(first, _)| first);
            *open.rendered = Some((first, after.sequence));
        } else {
            *open.rendered = None;
            if copied.is_some() {
                return Err(ClipboardReadError::OfferChanged);
            }
        }
        Ok(value)
    }

    /// The registered formats a flavour is read from, first held first.
    fn formats_of(mime: &str) -> impl Iterator<Item = u32> {
        let names: &[&str] = match mime {
            SVG => &["image/svg+xml"],
            PDF => &["Portable Document Format", "application/pdf"],
            EPS => &["Encapsulated PostScript", "application/postscript"],
            PNG => &["PNG"],
            mime if mime == CRAFT_OBJECTS.mime => &[CRAFT_OBJECTS.windows],
            mime => registered_format(mime).map_or(&[], |format| std::slice::from_ref(&format.windows)),
        };
        names.iter().filter_map(|n| raw::register_format(n)).map(NonZeroU32::get)
    }

    /// Whether the clipboard lists copied files or one of `mimes`, by the formats' names alone.
    pub(super) fn has(mimes: &[&str]) -> bool {
        raw::is_format_avail(formats::CF_HDROP)
            || mimes.iter().any(|&mime| match mime {
                TEXT => raw::is_format_avail(formats::CF_UNICODETEXT),
                BITMAP => DIBS.into_iter().chain(formats_of(PNG)).any(raw::is_format_avail),
                EMF => raw::is_format_avail(formats::CF_ENHMETAFILE),
                mime => formats_of(mime).any(raw::is_format_avail),
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn shortcut_without_an_offer_reports_busy() {
            let _held = CLIPBOARD_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(matches!(shortcut_text(None), Err(ClipboardError::Busy)));
        }
    }
}

/// The macOS pasteboard's change count, which `Services::clipboard_changes` samples around a paste
/// of a picture beside its address.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::NSPasteboard;

    /// The general pasteboard's change count.
    pub(crate) fn change_count() -> Option<u64> {
        autoreleasepool(|_| u64::try_from(NSPasteboard::generalPasteboard().changeCount()).ok())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use vectorcraft_engine::cmd::clipboard::{EMF, EPS, PASTE_ORDER, PDF, SVG};

    use super::*;

    fn dir(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("vectorcraft-clipboard-{name}-")).tempdir().unwrap()
    }

    #[test]
    fn test_directory_is_removed_when_its_handle_is_dropped() {
        let dir = dir("cleanup");
        let path = dir.path().to_path_buf();
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![];
        image::RgbaImage::new(w, h).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn the_first_copied_file_that_is_art_pastes() {
        let d = dir("art");
        let (notes, red, art) = (d.path().join("notes.txt"), d.path().join("red image.png"), d.path().join("art.svg"));
        std::fs::write(&notes, "not art").unwrap();
        std::fs::write(&red, png(3, 2)).unwrap();
        std::fs::write(&art, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        // Missing files, folders and text are skipped.
        let f = copied_file(vec![d.path().join("gone.png"), d.path().to_path_buf(), notes.clone(), red.clone(), art.clone()], &PASTE_ORDER).unwrap();
        assert_eq!((f.mime, f.data), (PNG, png(3, 2)));
        assert_eq!(copied_file(vec![art.clone(), red.clone()], &PASTE_ORDER).map(|f| f.mime), Some(SVG));
        // Only what Paste asks for.
        assert_eq!(copied_file(vec![art, red.clone()], &[BITMAP]).map(|f| f.mime), Some(PNG));
        assert!(copied_file(vec![red], &[TEXT]).is_none());
        assert!(copied_file(vec![notes], &PASTE_ORDER).is_none());
        assert!(copied_file(vec![], &PASTE_ORDER).is_none());
    }

    /// An .eps file copied in a file manager pastes as EPS.
    #[test]
    fn a_copied_eps_file_pastes() {
        let d = dir("eps");
        let eps = d.path().join("equation.eps");
        std::fs::write(&eps, "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n0 0 10 10 rectfill\n").unwrap();
        assert_eq!(copied_file(vec![eps.clone()], &PASTE_ORDER).map(|f| f.mime), Some(EPS));
        assert!(copied_file(vec![eps], &[BITMAP, TEXT]).is_none());
    }

    /// A DXF drawing or an HP-GL plot file copied in a file manager pastes as vector art.
    #[test]
    fn a_copied_cad_file_pastes() {
        use vectorcraft_engine::cmd::clipboard::{DXF, HPGL};
        let d = dir("cad");
        let (dxf, plot) = (d.path().join("plan.dxf"), d.path().join("part.plt"));
        std::fs::write(&dxf, "0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n0\n0\nENDSEC\n0\nEOF\n").unwrap();
        std::fs::write(&plot, "IN;SP1;PA0,0;PD1016,0;PU;").unwrap();
        assert_eq!(copied_file(vec![dxf.clone()], &PASTE_ORDER).map(|f| f.mime), Some(DXF));
        assert_eq!(copied_file(vec![plot.clone()], &PASTE_ORDER).map(|f| f.mime), Some(HPGL));
        assert!(copied_file(vec![dxf, plot], &[BITMAP, TEXT]).is_none());
    }

    #[test]
    fn a_crlf_left_by_the_uri_list_is_ignored() {
        let d = dir("crlf");
        let red = d.path().join("red.png");
        std::fs::write(&red, png(2, 2)).unwrap();
        let with_cr = PathBuf::from(format!("{}\r", red.display()));
        assert_eq!(copied_file(vec![with_cr], &PASTE_ORDER).map(|f| f.mime), Some(PNG));
    }

    /// A copied file whose name is not valid Unicode pastes by the same rule as any other: with read roots, when it
    /// is inside them.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_copied_file_whose_name_is_not_unicode_pastes_inside_the_read_roots() {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};
        #[cfg(unix)]
        let mut name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
        #[cfg(windows)]
        let mut name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
        name.push(".png");
        let (inside, outside) = (dir("name-inside"), dir("name-outside"));
        let paths = [&inside, &outside].map(|folder| folder.path().join(&name));
        for path in &paths {
            match std::fs::write(path, png(3, 2)) {
                Ok(()) => {}
                // APFS refuses a name that isn't valid UTF-8 with EILSEQ (92 on macOS).
                Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => {
                    eprintln!("skipped: no file with such a name can be made here: {e}");
                    return;
                }
                Err(e) => panic!("{e}"),
            }
        }
        let roots = AutomationRoots::new(&[inside.path()], &[]).unwrap();
        let pastes = || paths.each_ref().map(|path| copied_file(vec![path.clone()], &PASTE_ORDER).map(|f| f.mime));
        assert_eq!(confine(roots.as_ref(), pastes), [Some(PNG), None]);
        assert_eq!(pastes(), [Some(PNG); 2]);
    }

    /// When another file is opened by the path of a copied file, the paste reads it only where that other file may
    /// be read.
    #[test]
    fn a_copied_file_is_checked_again_once_it_is_open() {
        use vectorcraft_engine::file_access::{AutomationRoots, confine};
        let (inside, outside) = (dir("opened-inside"), dir("opened-outside"));
        let [copied, other] = [&inside, &outside].map(|folder| folder.path().join("red.png"));
        for path in [&copied, &other] {
            std::fs::write(path, png(3, 2)).unwrap();
        }
        let roots = AutomationRoots::new(&[inside.path()], &[]).unwrap();
        let pastes = || {
            [&copied, &other].map(|opened| {
                let file = std::fs::File::open(opened).unwrap();
                read_copied_file(file, &copied, &PASTE_ORDER, MAX_BYTES).map(|f| f.mime)
            })
        };
        assert_eq!(confine(roots.as_ref(), pastes), [Some(PNG), None]);
        assert_eq!(pastes(), [Some(PNG); 2]);
    }

    /// A copied file of more than 64 MiB is skipped before it is read, and the next one pastes.
    #[test]
    fn an_oversized_copied_file_is_skipped_before_it_is_read() {
        let d = dir("oversized");
        let (big, small) = (d.path().join("big.png"), d.path().join("small.png"));
        std::fs::write(&big, png(2, 2)).unwrap();
        // Sparse where the file system allows: no 64 MiB is written.
        std::fs::OpenOptions::new().write(true).open(&big).unwrap().set_len(MAX_BYTES as u64 + 1).unwrap();
        std::fs::write(&small, png(3, 2)).unwrap();
        assert!(copied_file(vec![big.clone()], &PASTE_ORDER).is_none());
        let f = copied_file(vec![big, small], &PASTE_ORDER).unwrap();
        assert_eq!((f.mime, f.data), (PNG, png(3, 2)));
    }

    /// A copied file of exactly the limit pastes; one byte more and it is skipped.
    #[test]
    fn a_copied_file_pastes_up_to_the_limit() {
        let d = dir("limit");
        let art = d.path().join("art.svg");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        std::fs::write(&art, svg).unwrap();
        let read = |limit| copied_file_within(vec![art.clone()], &PASTE_ORDER, limit).map(|f| f.data);
        assert_eq!(read(svg.len()), Some(svg.as_bytes().to_vec()));
        assert_eq!(read(svg.len() - 1), None);
    }

    /// A file that grows past the limit after its size was checked is read to one byte past the
    /// limit and refused.
    #[test]
    fn the_rest_of_a_file_is_read_to_the_limit_at_most() {
        let read = |len: usize, head: usize| {
            let bytes = vec![7u8; len];
            let mut file = Cursor::new(bytes);
            let mut first = vec![0; head];
            file.read_exact(&mut first).unwrap();
            (read_rest(&mut file, first, 16).map(|d| d.len()), file.position())
        };
        assert_eq!(read(16, 4), (Some(16), 16));
        assert_eq!(read(0, 0), (Some(0), 0));
        assert_eq!(read(17, 4), (None, 17));
        assert_eq!(read(1000, 4), (None, 17));
        // First bytes already past the limit: nothing more is read.
        assert_eq!(read(1000, 20), (None, 20));
    }

    /// A copied file list of more than 1,024 files pastes none, before any file is looked at,
    /// wherever the list came from; 1,024 files paste the first that is art.
    #[test]
    fn a_copied_file_list_longer_than_the_limit_pastes_no_file() {
        let d = dir("many");
        let art = d.path().join("art.svg");
        std::fs::write(&art, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        let missing = |n: usize| (0..n).map(|i| d.path().join(format!("gone{i}.png"))).collect::<Vec<_>>();
        let last = [missing(MAX_URIS - 1), vec![art.clone()]].concat();
        assert_eq!(copied_file(last, &PASTE_ORDER).map(|f| f.mime), Some(SVG));
        // The art first: no file is opened past the count.
        let first = [vec![art.clone()], missing(MAX_URIS)].concat();
        assert!(copied_file(first, &PASTE_ORDER).is_none());
        assert!(copied_file([missing(MAX_URIS), vec![art]].concat(), &PASTE_ORDER).is_none());
    }

    #[test]
    fn clipboard_read_uses_later_data_or_keeps_the_first_error() {
        let read = |mime| match mime {
            SVG => Err("SVG read failed"),
            PDF => Err("PDF read failed"),
            TEXT => Ok(Some("readable text")),
            _ => Ok(None),
        };
        assert_eq!(first_read([SVG, EMF, TEXT], read), Ok(Some("readable text")));
        assert_eq!(first_read([SVG, EMF], read), Err("SVG read failed"));
        assert_eq!(first_read([EMF, BITMAP], read), Ok(None));
        assert_eq!(first_read([SVG, PDF], read), Err("SVG read failed"));
    }

    #[test]
    fn windows_ui_open_shares_the_retry_budget_between_lock_and_system() {
        use std::cell::Cell;
        use std::time::Duration;

        for open_after in [2, 9] {
            let clock = Cell::new(Duration::ZERO);
            let mut locks = 0;
            let mut opens = 0;
            let result = open_ui_clipboard(
                false,
                || {
                    locks += 1;
                    (locks == 9).then_some(())
                },
                || {
                    opens += 1;
                    (opens == open_after).then_some(())
                },
                || clock.get(),
                |delay| clock.set(clock.get() + delay),
            );
            if open_after == 2 {
                assert_eq!(result, Ok(((), ())));
            } else {
                assert!(matches!(result, Err(ClipboardError::Busy)));
            }
            assert!(opens < locks);
        }
    }

    #[test]
    fn windows_snapshot_open_does_not_retry_either_stage() {
        use std::time::Duration;

        for held in [false, true] {
            let mut locks = 0;
            let mut opens = 0;
            let result = open_ui_clipboard(
                true,
                || {
                    locks += 1;
                    held.then_some(())
                },
                || {
                    opens += 1;
                    None::<()>
                },
                || Duration::ZERO,
                |_| panic!("snapshot must not wait"),
            );
            assert!(matches!(result, Err(ClipboardError::Busy)));
            assert_eq!(locks, 1);
            assert_eq!(opens, usize::from(held));
        }
    }

    /// Sequence numbers that our own reads saw an owner's delayed rendering advance through keep
    /// the offer a queued paste captured; a new copy, or another owner, does not.
    #[test]
    fn delayed_rendering_keeps_the_offer_for_queued_reads() {
        let stamp = |sequence| ClipboardStamp { sequence, owner: Some(1), formats: None };
        let rendered = Some((stamp(10), 12));
        assert!(same_offer(&stamp(10), &stamp(12), rendered.as_ref()));
        assert!(same_offer(&stamp(11), &stamp(12), rendered.as_ref()));
        assert!(same_offer(&stamp(12), &stamp(12), None));
        assert!(!same_offer(&stamp(10), &stamp(13), rendered.as_ref()));
        assert!(!same_offer(&stamp(9), &stamp(12), rendered.as_ref()));
        assert!(!same_offer(&stamp(10), &ClipboardStamp { owner: Some(2), ..stamp(12) }, rendered.as_ref()));
        assert!(same_offer(&stamp(u32::MAX), &stamp(1), Some(&(stamp(u32::MAX), 1))));
    }

    #[test]
    fn queued_reads_require_a_retry_when_another_reader_renders_the_offer() {
        let stamp = |sequence, formats| ClipboardStamp { sequence, owner: Some(1), formats: Some(formats) };
        let copied = stamp(10, vec![1, 2]);
        assert!(same_offer(&copied, &stamp(10, vec![1, 2]), None));
        assert!(!same_offer(&copied, &stamp(12, vec![1, 2]), None));
        assert!(same_offer(&copied, &stamp(12, vec![1, 2]), Some(&(stamp(10, vec![1, 2]), 12))));
        assert!(!same_offer(&copied, &stamp(12, vec![1, 3]), None));
        assert!(!same_offer(&copied, &stamp(12, vec![2, 1]), None));
    }

    #[test]
    fn a_second_copy_from_the_same_owner_with_identical_formats_is_rejected() {
        let stamp = |sequence| ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1, 2]) };
        let copied = stamp(10);
        let rendered = Some((stamp(10), 12));
        assert!(!same_offer(&copied, &stamp(13), rendered.as_ref()));
    }

    /// A clipboard that holds `flavors` and lists `files`, or fails to list them with `files_fail`.
    #[derive(Default)]
    struct Fake {
        files: Option<Vec<PathBuf>>,
        files_fail: Option<ClipboardError>,
        flavors: Vec<Flavor>,
        file_reads: usize,
        /// The types each read with text asked for, in order.
        asked_with_text: Vec<Vec<String>>,
    }

    impl ClipboardBackend for Fake {
        fn write(&mut self, _: &[Flavor]) -> Result<usize, ClipboardError> {
            Ok(0)
        }
        fn read(&mut self, mimes: &[&str], _: u64) -> Result<Option<Flavor>, ClipboardError> {
            Ok(mimes.iter().find_map(|&mime| self.flavors.iter().find(|f| f.mime == mime)).map(|f| Flavor::new(f.mime.to_string(), f.data.clone())))
        }
        fn read_image(&mut self, _: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
            Ok(None)
        }
        fn read_files(&mut self, _: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
            self.file_reads += 1;
            match self.files_fail.clone() {
                Some(error) => Err(error),
                None => Ok(self.files.clone()),
            }
        }
        fn formats(&mut self) -> Vec<String> {
            self.flavors.iter().map(|f| f.mime.to_string()).collect()
        }
        fn has(&mut self, mimes: &[&str]) -> bool {
            mimes
                .iter()
                .any(|&mime| self.flavors.iter().any(|f| f.mime == mime) || (mime == craft::platform::clipboard::URI_LIST && self.files.is_some()))
        }
        /// The flavour with the clipboard's text, as the system clipboard observes it on Linux.
        fn try_read_later_with_text(
            &mut self,
            mimes: &[&str],
            limit: u64,
            _: u64,
        ) -> Result<Option<craft::platform::clipboard::TryLaterReadWithText>, ClipboardError> {
            self.asked_with_text.push(mimes.iter().map(|&m| m.to_owned()).collect());
            let text = self.read(&[TEXT], limit)?.map(|f| f.data);
            Ok(self.read(mimes, limit)?.map(|flavor| {
                Box::new(move || Ok(Some(craft::platform::clipboard::FlavorWithText { flavor, text })))
                    as craft::platform::clipboard::TryLaterReadWithText
            }))
        }
    }

    /// `fake` behind the wrapper, without the app's clipboard lock, so tests that run at once
    /// don't wait for each other.
    fn fake_clipboard(fake: Fake) -> Clipboard<Fake> {
        Clipboard {
            system: fake,
            #[cfg(windows)]
            serialized: false,
        }
    }

    fn read_mime(cb: &mut Clipboard<Fake>, mimes: &[&str]) -> Option<String> {
        cb.read(mimes, u64::MAX).unwrap().map(|f| f.mime.to_string())
    }

    /// Files copied in a file manager paste before the clipboard's other formats when one of them
    /// is art, also from a read off the UI thread; a paste of text alone doesn't list them, and a
    /// bitmap read takes a PNG as its bytes.
    #[test]
    fn copied_art_pastes_before_the_clipboards_formats() {
        let d = dir("fake");
        let (notes, art) = (d.path().join("notes.txt"), d.path().join("art.svg"));
        std::fs::write(&notes, "not art").unwrap();
        std::fs::write(&art, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap();
        let fake = Fake {
            files: Some(vec![notes.clone(), art]),
            flavors: vec![Flavor::new(TEXT, b"the paths".to_vec()), Flavor::new(PNG, png(2, 2))],
            ..Fake::default()
        };
        let mut cb = fake_clipboard(fake);
        assert_eq!(read_mime(&mut cb, &PASTE_ORDER).as_deref(), Some(SVG));
        let later = cb.try_read_later(&PASTE_ORDER, u64::MAX).unwrap().expect("the files are listed");
        assert_eq!(later().unwrap().map(|f| f.mime.to_string()).as_deref(), Some(SVG));
        let listed = cb.system.file_reads;
        assert_eq!(read_mime(&mut cb, &[TEXT]).as_deref(), Some(TEXT));
        assert_eq!(read_mime(&mut cb, &[URI_LIST]), None);
        assert_eq!(cb.system.file_reads, listed, "neither a paste of text nor a read of the list alone looks for art in the files");
        assert_eq!(read_mime(&mut cb, &[BITMAP]).as_deref(), Some(PNG));
        #[cfg(not(windows))]
        assert!(cb.has(&[SVG]));

        cb.system.files = Some(vec![notes]);
        assert_eq!(read_mime(&mut cb, &PASTE_ORDER).as_deref(), Some(TEXT));
        let later = cb.try_read_later(&PASTE_ORDER, u64::MAX).unwrap().expect("the text is held");
        assert_eq!(later().unwrap().map(|f| f.mime.to_string()).as_deref(), Some(TEXT));
    }

    /// A file list that can't be read is the paste's error only when nothing else reads; a busy
    /// clipboard is the error at once, and a list of too many files names none.
    #[test]
    fn a_file_list_error_is_reported_only_when_nothing_else_reads() {
        let list_error = ClipboardError::Other("the file list".into());
        let fake = Fake { files_fail: Some(list_error.clone()), flavors: vec![Flavor::new(TEXT, b"text".to_vec())], ..Fake::default() };
        let mut cb = fake_clipboard(fake);
        assert_eq!(read_mime(&mut cb, &PASTE_ORDER).as_deref(), Some(TEXT));
        cb.system.flavors.clear();
        assert_eq!(cb.read(&PASTE_ORDER, u64::MAX).err(), Some(list_error.clone()));
        assert_eq!(cb.try_read_later(&PASTE_ORDER, u64::MAX).err(), Some(list_error));
        cb.system.files_fail = Some(ClipboardError::TooManyFiles { limit: MAX_URIS });
        assert_eq!(read_mime(&mut cb, &PASTE_ORDER), None);
        cb.system.flavors.push(Flavor::new(TEXT, b"text".to_vec()));
        cb.system.files_fail = Some(ClipboardError::Busy);
        assert_eq!(cb.read(&PASTE_ORDER, u64::MAX).err(), Some(ClipboardError::Busy));
    }

    /// A copy (VectorCraft's own or the Craft apps' objects) pastes up to the size Copy writes one
    /// at ([`CLIPBOARD_LIMITS`]), in this process's reads and in the Windows offer read.
    #[test]
    fn a_copy_pastes_up_to_the_size_copy_writes_it_at() {
        for mime in COPIES {
            assert_eq!(foreign_limit(mime, 0), CLIPBOARD_LIMITS.app_bytes, "{mime}");
        }
        let large = vec![0; MAX_BYTES + 1];
        let mut cb = fake_clipboard(Fake { flavors: vec![Flavor::new(COPIES[0], large)], ..Fake::default() });
        assert!(cb.read(&[COPIES[0]], CLIPBOARD_LIMITS.app_bytes).unwrap().is_some());
    }

    /// Another app's PDF of more than [`MAX_BYTES`] is refused under the caller's larger limit, at
    /// once and off the UI thread; a bitmap keeps the caller's limit.
    #[test]
    fn another_apps_format_over_the_limit_is_refused() {
        let over = vec![0; MAX_BYTES + 1];
        let fake = Fake { flavors: vec![Flavor::new(PDF, over.clone()), Flavor::new(PNG, over)], ..Fake::default() };
        let mut cb = fake_clipboard(fake);
        let too_large = Some(ClipboardError::TooLarge { limit: MAX_BYTES as u64 });
        assert_eq!(cb.read(&[PDF], 1 << 30).err(), too_large);
        let later = cb.try_read_later(&[PDF], 1 << 30).unwrap().expect("the PDF is held");
        assert_eq!(later().err(), too_large);
        assert_eq!(cb.read(&[PNG], 1 << 30).unwrap().map(|f| f.data.len()), Some(MAX_BYTES + 1));
    }

    /// The bitmap that replaces a picture's address comes with the text seen after it, asked for as
    /// a PNG first; the copied files are not listed.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_bitmap_read_with_text_passes_the_text_on() {
        let fake = Fake {
            files: Some(vec![PathBuf::from("/art.svg")]),
            flavors: vec![Flavor::new(TEXT, b"https://example.com/a.png".to_vec()), Flavor::new(PNG, png(2, 2))],
            ..Fake::default()
        };
        let mut cb = fake_clipboard(fake);
        let read = cb.try_read_later_with_text(&[BITMAP], u64::MAX, 1024).unwrap().expect("the PNG is held");
        let read = read().unwrap().expect("the PNG is read");
        assert_eq!((read.flavor.mime.as_ref(), read.text.as_deref()), (PNG, Some(&b"https://example.com/a.png"[..])));
        assert_eq!(cb.system.asked_with_text, [vec![PNG.to_owned(), BITMAP.to_owned()]]);
        assert_eq!(cb.system.file_reads, 0, "the copied files are not listed");
    }

    /// A replaced offer comes with the text of the copy that replaced it, or none beside a copy
    /// without text. A clipboard that was emptied holds no other copy.
    #[cfg(unix)]
    #[test]
    fn a_replaced_offer_gives_the_text_copied_since() {
        let holding = |flavors| Fake { flavors, ..Fake::default() };
        let text = || Flavor::new(TEXT, b"New".to_vec());
        assert_eq!(offer_state(false, &mut holding(vec![text()])), OfferState::Kept);
        assert_eq!(offer_state(true, &mut holding(vec![text()])), OfferState::Replaced(Some(b"New".to_vec())));
        assert_eq!(offer_state(true, &mut holding(vec![Flavor::new(PNG, png(2, 2))])), OfferState::Replaced(None));
        assert_eq!(offer_state(true, &mut holding(vec![])), OfferState::Kept);
    }

    #[cfg(unix)]
    #[test]
    fn a_deferred_read_records_whether_it_took_a_copied_file() {
        let d = dir("took-file");
        let (notes, art) = (d.path().join("notes.txt"), d.path().join("art.svg"));
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        std::fs::write(&notes, "not art").unwrap();
        std::fs::write(&art, svg).unwrap();
        let mut cb = fake_clipboard(Fake { files: Some(vec![art]), flavors: vec![Flavor::new(TEXT, b"words".to_vec())], ..Fake::default() });

        let read = cb.try_read_later(&PASTE_ORDER, u64::MAX).unwrap().unwrap();
        assert_eq!(read().unwrap().map(|f| f.mime.to_string()).as_deref(), Some(SVG));
        assert!(TOOK_FILE.replace(false));

        let read = cb.try_read_later(&PASTE_ORDER, 1).unwrap().unwrap();
        assert!(matches!(read(), Err(ClipboardError::TooLarge { limit: 1 })));
        assert!(TOOK_FILE.get());

        for files in [Some(vec![notes]), None] {
            cb.system.files = files;
            for previous in [false, true] {
                let read = cb.try_read_later(&PASTE_ORDER, u64::MAX).unwrap().unwrap();
                TOOK_FILE.set(previous);
                assert_eq!(read().unwrap().map(|f| f.mime.to_string()).as_deref(), Some(TEXT));
                assert!(!TOOK_FILE.get());
            }
        }
    }

    #[test]
    fn a_bitmap_is_asked_for_as_a_png_first() {
        assert_eq!(asked(&[TEXT, BITMAP]), [TEXT, PNG, BITMAP]);
        assert_eq!(asked(&[PNG, TEXT, BITMAP]), [PNG, TEXT, BITMAP]);
        assert_eq!(asked(&[SVG, TEXT]), [SVG, TEXT]);
        assert_eq!(asked(&[FORMATS_ONLY, EMF, BITMAP]), [EMF, PNG, BITMAP]);
    }

    /// A read of the clipboard's own formats, as after a copied `.eps` that can't be read, takes no
    /// copied file: the next one is another picture. A user's paste of the two reports the first.
    #[test]
    fn a_copied_file_that_cannot_be_read_does_not_give_way_to_the_next() {
        let d = dir("next");
        let (eps, plot) = (d.path().join("logo.eps"), d.path().join("part.plt"));
        std::fs::write(&eps, "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 10 10\n%%EndComments\nfrobnicate\n").unwrap();
        std::fs::write(&plot, "IN;SP1;PA0,0;PD1016,0;PU;").unwrap();
        let mut cb = fake_clipboard(Fake { files: Some(vec![eps, plot]), flavors: vec![Flavor::new(EMF, vec![1])], ..Fake::default() });
        assert_eq!(read_mime(&mut cb, &PASTE_ORDER).as_deref(), Some(EPS));
        assert_eq!(read_mime(&mut cb, &[FORMATS_ONLY, EMF]).as_deref(), Some(EMF));
        cb.system.flavors.clear();
        assert_eq!(read_mime(&mut cb, &[FORMATS_ONLY, EMF]), None);
        assert!(cb.try_read_later(&[FORMATS_ONLY, EMF], u64::MAX).unwrap().is_none());

        let services = vectorcraft_ui_egui::Services { clipboard: Some(Box::new(cb)), ..Default::default() };
        let mut app = vectorcraft_ui_egui::VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        let error = app.run("edit.paste", serde_json::json!({})).unwrap_err();
        assert!(error.contains("frobnicate"), "{error}");
    }

    /// The pixels of a `CF_DIBV5` read as the BMP file it is the body of.
    fn dib_pixels(dib: &[u8]) -> Vec<u8> {
        let mut bmp = b"BM".to_vec();
        bmp.extend((14 + dib.len() as u32).to_le_bytes());
        bmp.extend([0; 4]);
        bmp.extend((14u32 + 124).to_le_bytes());
        bmp.extend(dib);
        image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).expect("the DIBV5 must decode").to_rgba8().into_raw()
    }

    #[test]
    fn editor_image_formats_preserve_alpha_and_row_order() {
        let colors = [egui::Color32::from_rgba_unmultiplied(255, 0, 0, 96), egui::Color32::from_rgba_unmultiplied(0, 0, 255, 192)];
        let image = egui::ColorImage::new([1, 2], colors.to_vec());
        let expected: Vec<u8> = colors.iter().flat_map(egui::Color32::to_srgba_unmultiplied).collect();
        let (png, dib) = editor_image_formats(&image).expect("the image must encode in both clipboard formats");
        assert_eq!(decode_png(&png).expect("the PNG must decode").rgba, expected);
        assert_eq!(dib_pixels(&dib), expected);
        assert_eq!(dib[..4], 124u32.to_le_bytes());
        assert_eq!(dib[108..112], 4u32.to_le_bytes());
    }

    #[test]
    fn editor_image_formats_reject_inconsistent_dimensions() {
        for size in [[0, 1], [2, 1], [i32::MAX as usize + 1, 1], [i32::MAX as usize, 2]] {
            let mut image = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
            image.size = size;
            assert_eq!(editor_image_formats(&image).expect_err("invalid image must not encode").kind(), std::io::ErrorKind::InvalidInput);
        }
    }
}
