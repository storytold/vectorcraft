use std::sync::atomic::AtomicU64;

use craft::platform::clipboard::ClipboardBackend;
use craft::platform::drag_out::{DragError, DragOut};
use craft::ui::runtime::pen::PenSource;
use vectorcraft_doc::source::{OpenFile, SourceError};

use super::{Arc, Mutex, Receiver, background, place, print};

pub type CheckApplicationFn = Box<dyn Fn(&str) -> Result<(), String>>;
pub type OpenApplicationFn = Box<dyn FnMut(&str, &str) -> Result<bool, String>>;

pub type ReadFn = Box<dyn Fn(&str) -> Result<Vec<u8>, String>>;

/// Open a regular file once so a document read can continue after a bounded probe.
pub type OpenReaderFn = Box<dyn Fn(&str) -> Result<OpenedFile, String>>;

/// A file open for reading ([`OpenReaderFn`]).
pub struct OpenedFile {
    pub reader: Box<dyn std::io::Read>,
    /// The real path of the open file; `None` when it isn't known.
    pub real: Option<std::path::PathBuf>,
}

impl OpenedFile {
    /// `file`, opened by `path`, with the real path of the open file
    /// ([`opened_path`](vectorcraft_plugins::registry::opened_path)). What `path` leads to by now doesn't
    /// matter where the system names an open file. Elsewhere, as on FreeBSD, `path` is looked up again, and
    /// the real path isn't known when it no longer leads to `file`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(file: std::fs::File, path: &str) -> Self {
        let real = vectorcraft_plugins::registry::opened_path(&file, std::path::Path::new(path)).ok();
        Self { reader: Box::new(file), real }
    }
}

/// Open a regular file for a reader that takes parts of it.
pub type OpenSourceFn = Box<dyn Fn(&str) -> Result<OpenFile, SourceError>>;

/// The first `max` bytes of the file at a path (all of it when it is shorter); the rest of the file
/// is not read.
pub type ReadHeadFn = Box<dyn Fn(&str, usize) -> Result<Vec<u8>, String>>;

/// Creates a whole new file; `Ok(false)` means its name is already taken.
pub type WriteNewFn = Arc<dyn Fn(&str, &[u8]) -> Result<bool, String> + Send + Sync>;

pub type WriteFn = Box<dyn FnMut(&str, &[u8]) -> Result<(), String>>;

/// A save writer that keeps typed filesystem failures, on either the UI or background thread.
pub type SaveWriteFn = Arc<dyn Fn(&str, &[u8]) -> vectorcraft_engine::Result<()> + Send + Sync>;

/// A typed save writer for native files encoded directly into the output.
pub type SaveStreamFn =
    Arc<dyn Fn(&str, &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>) -> vectorcraft_engine::Result<()> + Send + Sync>;

/// Shared, so Background Save and Export can check from a worker thread too.
pub type ExistsFn = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub type Inbox = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// Starts a browser download of the bytes under a file name; an error when it couldn't be started
/// (the save or export then fails as a refused write does: #1693).
pub type DownloadFn = Box<dyn FnMut(&str, &[u8]) -> Result<(), String>>;

/// Whether a URL from a document may open in the browser: an `http:`, `https:` or `mailto:` URL
/// without control characters. The system hands other schemes (`file:`, application schemes) to
/// other programs.
pub(crate) fn browsable_url(url: &str) -> Result<(), String> {
    let scheme = url.split_once(':').map_or("", |(s, _)| s);
    if ["http", "https", "mailto"].iter().any(|k| scheme.eq_ignore_ascii_case(k)) && !url.chars().any(char::is_control) {
        Ok(())
    } else {
        Err(format!("only http, https and mailto URLs open in the browser, not “{url}”"))
    }
}

/// Shows a file in the system file manager, or opens it in its app. `Ok` means that the system took the file: it can
/// still report an error later ([`Services::launches`]).
pub type RevealFn = Box<dyn FnMut(&str) -> Result<(), String>>;

/// The files and links that the host hands to the system.
pub struct Launches {
    /// How many there were. The host counts each one before it starts its opener, so this is the number of the last one.
    pub count: Arc<AtomicU64>,
    /// The end of each one that the system took, and of each link that it refused. The host wakes the window for an end
    /// with an error.
    pub ended: Receiver<LaunchEnd>,
}

/// The opener of a file or a link has ended, or it can't report an error.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchEnd {
    /// The number of the file or the link ([`Launches::count`]).
    pub launch: u64,
    /// The message for the status bar when the system could not open or show it, in English, with the path and the reason.
    pub error: Option<String>,
}

/// What the app does with the error of a [`LaunchEnd`]. It returns the error that the status bar is to show.
pub(crate) type LaunchFailed = Box<dyn FnOnce(&mut crate::VectorcraftApp, String) -> Option<String>>;

/// Opens a file in a fixed app; `Ok(false)` when that app isn't installed.
pub type OpenInFn = Box<dyn FnMut(&str) -> Result<bool, String>>;

/// Hands a drag to the system, which takes it to another app from the window of the viewport the press was in. After
/// `Ok`, the drag's end callback runs once, for a drop and for a cancel; until then no other drag leaves the app.
pub type DragOutFn = Box<dyn FnMut(&egui::Context, egui::ViewportId, DragOut) -> Result<(), DragError>>;

/// Platform services injected by the host app (desktop or web). File dialogs, URLs and the screen
/// color picker are the framework host's.
#[derive(Default)]
pub struct Services {
    /// The system clipboard (desktop). Without it (tests, the web before its host sets one) copies
    /// stay inside the app.
    pub clipboard: Option<Box<dyn ClipboardBackend>>,
    /// Takes a clipboard snapshot whose data can be read on the paste worker.
    pub clipboard_read_later: Option<crate::sysclip::PrepareClipboardRead>,
    /// Reads the first of the formats on the UI thread, without making an offer that
    /// `clipboard_read_later` captured look changed (Windows). Without it, `clipboard` reads them.
    pub clipboard_check: Option<crate::sysclip::CheckClipboard>,
    /// Captures the clipboard's offer as a paste is given, so that the paste fails when another copy
    /// replaces it before the worker has read it (macOS and Linux; `clipboard_read_later` does both on Windows).
    pub clipboard_offer: Option<crate::sysclip::CaptureOffer>,
    /// The system clipboard's change counter, sampled around a paste of a picture beside its address,
    /// after a Copy that could not be written to notice a later copy of the same text, and after a
    /// `clipboard.import*` command to notice a later copy.
    /// The check beside a picture allows for a counter that also moves when an app supplies a format
    /// on demand. The checks after a failed Copy and after an import need one that moves only when an
    /// app takes the clipboard, as the macOS pasteboard's change count does.
    pub clipboard_changes: Option<Box<dyn Fn() -> Option<u64>>>,
    /// Makes a second clipboard connection on the paste probe's own thread (Linux), so an
    /// unresponsive clipboard owner never stalls a frame. Without it Paste checks the clipboard in
    /// line, a few times a second.
    pub clipboard_probe: Option<Box<dyn FnOnce() -> Box<dyn ClipboardBackend> + Send>>,
    /// Starts a drag into another app (macOS). Without it, art dragged out of the app's windows goes nowhere.
    pub drag_out: Option<DragOutFn>,
    /// The pen the host reads itself (tablet APIs the window system doesn't route): the same
    /// handle the host installs for the framework's pointer feed ([`crate::stylus::share_pen`]).
    pub pen: Option<PenSource>,
    /// Told what the active tool takes from a pen (Windows: the host opens the tablet driver's
    /// Wintab context only while the tool takes what the context reads). Without it nothing is told.
    pub pen_use: Option<Box<dyn FnMut(crate::stylus::PenUse)>>,
    pub read: Option<ReadFn>,
    pub open_reader: Option<OpenReaderFn>,
    /// Open a document whose reader takes parts of the file (desktop). Without it, or for any other
    /// document, the file is read whole with `open_reader`, `read_head` or `read`.
    pub open_source: Option<OpenSourceFn>,
    /// Read at most a number of bytes from a file (desktop). A file with a size limit is read one
    /// byte past the limit, so a larger file is refused without reading all of it. Without it, the
    /// whole file is read with `read`.
    pub read_head: Option<ReadHeadFn>,
    pub write: Option<WriteFn>,
    /// Is there a file or folder at a path (desktop)? The app asks before replacing a file that a
    /// save panel's name names once the app gives it an extension, and before a save or export
    /// replaces a file it writes beside that one (a file per artboard, a linked image). Without it,
    /// no file counts as there.
    pub exists: Option<ExistsFn>,
    /// Files that arrived asynchronously (web drops): (name, bytes).
    pub inbox: Option<Inbox>,
    /// Web: files the page's script handed over (`window.vectorcraft.openFile`). They open as
    /// automation's.
    pub page_inbox: Option<Inbox>,
    /// Web: trigger a browser download instead of writing a path.
    pub download: Option<DownloadFn>,
    /// Web: saves go to a hosting page that keeps files by name.
    pub host_bridge: bool,
    /// Files that arrived asynchronously to be placed (web: dropped on the canvas).
    pub place_inbox: Option<place::PlaceInbox>,
    /// Web: fonts dropped on Create Font, read after the drop.
    pub font_inbox: Option<place::FontInbox>,
    /// File → Show in Folder: select a file in the system file manager (desktop).
    pub reveal: Option<RevealFn>,
    /// Write a file from any thread (desktop): lets Background Save and Export write off the UI
    /// thread ([`background`]). Without it they run at once.
    pub write_shared: Option<background::SharedWriteFn>,
    /// Exclusive creation for exports: never replace a destination without consent.
    pub write_new: Option<WriteNewFn>,
    /// Writes a file from any thread with what a filler writes into it on desktop. Native saves and
    /// Export As encode directly into the writer, and so does Export Selection to a known path. A file
    /// encoded before its path is known, or before a question about replacing it, is copied into the
    /// writer from a temporary file.
    /// Without this service, output is encoded in memory and written with `write` or `write_shared`.
    pub stream_shared: Option<background::SharedStreamFn>,
    /// Typed writers for document saves only. Without them the existing string writers are used
    /// and failures keep their normal dialog. Downloads never use these callbacks.
    pub save_write: Option<SaveWriteFn>,
    pub save_stream: Option<SaveStreamFn>,
    /// Open a file (or a folder) in the system's default app for it (desktop: Edit Original, Show
    /// Package, View PDF after Saving). Without it (the web) Edit Original and Show Package answer with an error.
    pub open_file: Option<RevealFn>,
    /// Open a `file:` URL of a file the app wrote (Save for Web's and SVG
    /// Options' Show in Browser) in the web browser (desktop). The UI runtime's link
    /// opener opens only `http`, `https` and `mailto` links. Without it the URL goes to egui like
    /// any other link. It also opens a PDF whose viewer reports an error after it took the file.
    pub open_file_url: Option<RevealFn>,
    /// The files and links that the host hands to the system (desktop). The status bar shows the
    /// errors that the system reports for them later. Without it only an error at once is shown.
    pub launches: Option<Launches>,
    /// Open a file in PhotoCraft where it is installed (desktop: Edit Original of a raster image
    /// with Preferences › File Handling › Use System Defaults for Edit Original off); `Ok(false)`
    /// when it isn't. Without it Edit Original uses `open_file`.
    pub open_in_photocraft: Option<OpenInFn>,
    /// Validate a native-picked application before keeping it as the raster editor.
    pub check_application: Option<CheckApplicationFn>,
    /// Launch a native-picked application with one file argument; false only when absent.
    pub open_in_application: Option<OpenApplicationFn>,
    /// Web: start the workers that check plug-ins being installed and run filters
    /// ([`crate::plugin_runs`]). Without it a filter that would run on a thread of its own runs at
    /// once where there are no threads, and a module is checked on the page.
    pub plugin_workers: Option<Box<dyn crate::plugin_runs::Workers>>,
    /// Where Data Recovery keeps its copies when not in a folder (the web's browser storage;
    /// tests): installed into the session ([`vectorcraft_engine::cmd::recovery`]).
    pub recovery_store: Option<std::sync::Arc<dyn vectorcraft_engine::cmd::recovery::RecoveryStore>>,
    /// Web: keeps the fonts of Type › Add Font Files… between visits ([`crate::kept_fonts`]). Without
    /// it they last for the browser session.
    pub kept_fonts: Option<std::rc::Rc<dyn crate::kept_fonts::KeptFontStore>>,
    /// File → Print: the system's printers and print queue (desktop), the browser's print dialog
    /// (web). Without it Print saves the job as a PDF.
    pub print: Option<Box<dyn print::PrintService>>,
    /// The macOS menu bar, when the desktop app installed one: the in-window menus are hidden then.
    pub native_menu: Option<craft::menu::NativeMenu>,
    /// The density of the display that shows most of the main window, in the window's points
    /// (before UI Scaling) per inch, from the physical size the system reports for that display.
    /// The desktop host keeps it current as the window moves between displays. With Display Print
    /// Size at 100% Zoom, 100% shows one document inch in this many points ([`crate::state::print_ppi`]).
    /// [`ScreenPpi::Unread`] on the web and until the host's first reading; a display that
    /// reports no size reads as `Read(None)`. Either way an inch then takes 96 points. The views
    /// the main window shows count from it; a document floating in an OS window of its own counts
    /// from the display that shows that window ([`Self::screens`]).
    pub screen_ppi: ScreenPpi,
    /// The connected displays with their densities, kept current by the desktop host while
    /// Display Print Size at 100% Zoom is on, for the document windows floating in OS windows of
    /// their own ([`screen_ppi_at`]). Empty on the web.
    pub screens: Vec<ScreenDensity>,
    /// Inverts the colors under selected text (Preferences › Type › Invert Colors Under Selected Text), in windows drawn
    /// with wgpu. Without it a tint marks selected text.
    pub invert_triangles: Option<crate::canvas::InvertTriangles>,
    /// The text Help › Copy Troubleshooting Info copies (desktop: the platform, the graphics
    /// processor, recent commands and frame times, and the hang reports of this session and the
    /// one before). Without it the command copies the version only ([`crate::troubleshooting`]).
    pub troubleshooting: Option<Box<dyn Fn() -> String>>,
}

/// The density of a display as far as the host has read it ([`Services::screen_ppi`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ScreenPpi {
    /// Not read yet.
    #[default]
    Unread,
    /// Read: its points to an inch, `None` for a display that reports no physical size.
    Read(Option<f64>),
}

impl ScreenPpi {
    /// The points to an inch, when the display was read and reports a size.
    pub fn ppi(self) -> Option<f64> {
        match self {
            Self::Read(ppi) => ppi,
            Self::Unread => None,
        }
    }
}

/// A connected display ([`Services::screens`]): where it is on the desktop, in the physical pixels
/// winit gives its position and size in, its scale factor, and its density in points (at that
/// scale factor) per inch: `Read(None)` where the system reports no physical size for it, and
/// unread while it has not answered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenDensity {
    /// Left, top, width and height in physical pixels.
    pub rect: [i32; 4],
    pub scale: f64,
    pub ppi: ScreenPpi,
}

/// The density of the display that shows most of the viewport `ctx` draws, from `screens`: of the
/// displays at the viewport's scale factor, the one whose rect covers the largest part of the
/// viewport, in the physical pixels of that scale factor. On macOS each display's pixels are its
/// points times its own scale factor, so displays of different scales can overlap in those pixels
/// and the scale tells them apart. `None` when the viewport reports no position (Wayland, the web)
/// or covers no display.
pub fn screen_ppi_at(screens: &[ScreenDensity], ctx: &egui::Context) -> Option<ScreenPpi> {
    let (rect, ppp, native) = ctx.input(|i| (i.viewport().outer_rect, i.pixels_per_point(), i.viewport().native_pixels_per_point));
    let (rect, ppp, native) = (rect?, f64::from(ppp), f64::from(native?));
    let [l, t, r, b] = [rect.left(), rect.top(), rect.right(), rect.bottom()].map(|v| f64::from(v) * ppp);
    if ![l, t, r, b].iter().all(|v| v.is_finite()) {
        return None;
    }
    let covered = |s: &ScreenDensity| {
        let [x, y, w, h] = s.rect.map(f64::from);
        ((r.min(x + w) - l.max(x)).max(0.0)) * ((b.min(y + h) - t.max(y)).max(0.0))
    };
    let best = screens.iter().filter(|s| (s.scale - native).abs() < 1e-3).map(|s| (covered(s), s)).max_by(|a, b| a.0.total_cmp(&b.0))?;
    (best.0 > 0.0).then_some(best.1.ppi)
}
