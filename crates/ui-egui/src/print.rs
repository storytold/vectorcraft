//! Printing through the platform. The host app installs a [`PrintService`] ([`crate::Services`]):
//! the desktop hands the job to the system's print spooler, the web to the browser's print dialog.
//! `file.print` with settings sends the engine's print-ready data to it: PostScript for a printer
//! whose driver is a PostScript driver when Send as PostScript is on ([`PrintService::uses_postscript`],
//! which the desktop reads from the driver so a print-and-cut queue keeps `CutContour` and other
//! named inks), a PDF to every other printer, or saves the PDF when asked to (`toFile`, `path`) or
//! when there is no print service; a PostScript file (`format: "postscript"`, or a `.ps` path) is
//! always saved. `print.printers` lists the printers, `print.printerOptions` a printer's driver
//! options (the paper tray, the media type…), which the print settings keep (`printerOptions`) and the job carries.
//!
//! A script run started in the app gets the printers of a service that lets scripts print
//! ([`PrintService::scripts_may_print`], the desktop's), as names only. The jobs a script prepares
//! for them are sent after the run's changes are kept and the person approves them
//! ([`crate::dialogs::script_run::PRINT_KIND`], [`send_script_prints`]).

use serde_json::{Value, json};
use vectorcraft_engine::cmd::print::{PreviewArtwork, PrintTask, to_postscript};
use vectorcraft_engine::script::printing::{PreparedPrint, Printers};
use vectorcraft_pdf::Media;
use vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES;

use crate::{VectorcraftApp, io};

/// What [`PrintService::setup`] answers: the size of the paper chosen, in micrometers, and the orientation chosen;
/// `None` for one that did not change.
pub use craft::print::DriverSheet;
pub use craft::print::PrinterOption;
pub use craft::print::ui::Printer;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use std::time::Instant as PpdInstant;
#[cfg(target_arch = "wasm32")]
pub(crate) use web_time::Instant as PpdInstant;

/// The external file state used by both PPD preview caches.
#[derive(Clone, Debug, PartialEq)]
pub struct PpdStamp {
    path: String,
    len: u64,
    modified: std::time::SystemTime,
    // Unix change time also changes when a replacement preserves modification time.
    #[cfg(unix)]
    changed: (i64, i64),
    digest: Option<u64>,
}

impl PpdStamp {
    pub(crate) fn was_read(&self) -> bool {
        self.digest.is_some()
    }
}

/// Retry failures and check content at most once a second when metadata is unchanged.
pub(crate) const PPD_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

pub(crate) fn ppd_retry_due(failed: Option<PpdInstant>, now: PpdInstant) -> bool {
    failed.is_some_and(|at| now.saturating_duration_since(at) >= PPD_RETRY)
}

/// Metadata changes refresh immediately; periodic bounded content checks cover preserved metadata.
#[derive(Default)]
pub(crate) struct PpdWatch {
    stamp: Option<PpdStamp>,
    checked: Option<PpdInstant>,
}

impl PpdWatch {
    #[cfg(test)]
    pub(crate) fn hold_digest(&mut self, path: &str) -> Option<PpdStamp> {
        let digest = self.stamp.take()?.digest;
        let mut stamp = self.stamp(path)?;
        stamp.digest = digest;
        self.stamp = Some(stamp.clone());
        self.checked = Some(PpdInstant::now() + std::time::Duration::from_secs(86_400));
        Some(stamp)
    }

    pub(crate) fn stamp(&mut self, path: &str) -> Option<PpdStamp> {
        if path.is_empty() {
            self.stamp = None;
            self.checked = None;
            return None;
        }
        let now = PpdInstant::now();
        let metadata = vectorcraft_engine::file_access::check_read(path).ok().and_then(|_| std::fs::metadata(path).ok()).filter(|m| m.is_file());
        let Some(metadata) = metadata else {
            self.stamp = None;
            self.checked = None;
            return None;
        };
        let mut stamp = PpdStamp {
            path: path.to_string(),
            len: metadata.len(),
            modified: metadata.modified().ok()?,
            #[cfg(unix)]
            changed: {
                use std::os::unix::fs::MetadataExt;
                (metadata.ctime(), metadata.ctime_nsec())
            },
            digest: None,
        };
        if let Some(previous) = &self.stamp {
            stamp.digest = previous.digest;
            if stamp == *previous && !ppd_retry_due(self.checked, now) {
                return Some(previous.clone());
            }
        }
        stamp.digest = ppd_digest(path);
        self.checked = Some(now);
        self.stamp = Some(stamp.clone());
        Some(stamp)
    }
}

/// Hash at most the parser's input limit plus one byte, including for oversized files.
fn ppd_digest(path: &str) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    use std::io::Read;
    vectorcraft_engine::file_access::check_read(path).ok()?;
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take((vectorcraft_eps::MAX_PPD_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// A print job: a print-ready PDF, or PostScript when its printer takes PostScript, every copy
/// and page in it.
pub struct PrintJob<'a> {
    /// The printer; `None` = the system's default (the web: the browser's print dialog).
    pub printer: Option<&'a str>,
    /// The job's name in the print queue.
    pub title: &'a str,
    /// The print-ready PDF; empty when [`Self::postscript`] carries the job.
    pub pdf: &'a [u8],
    /// How many copies of `pdf` the print queue makes ([`PrintService::makes_copies`]); 1 when every copy is in it.
    pub copies: u32,
    /// Whether the queue's copies come out as complete sets.
    pub collate: bool,
    /// The printer driver's keyword for the paper the job prints on (`Letter`, `CR80`, `iso_a4_210x297mm`), sent to
    /// CUPS as the job's `media`; `None` leaves the paper to the queue.
    pub paper: Option<&'a str>,
    /// The job as PostScript, when the printer's driver is a PostScript driver: the printer's
    /// own interpreter gets the pages, with their named inks (a `CutContour` separation and
    /// the like) instead of the process colours a PDF rendered through GDI/Direct2D leaves.
    /// A raw job skips the driver, so the kept Setup… tray and media settings do not apply to
    /// it: the engine writes the paper and marks into the PostScript itself.
    pub postscript: Option<&'a [u8]>,
    /// Send the PDF to the printer's own PDF interpreter over its RAW TCP port instead of
    /// spooling it through the platform driver (Windows).
    pub direct_pdf: bool,
    /// The printer driver's job options (keyword, choice), such as `InputSlot` → `Tray2`: only
    /// options the printer offers, each with one of its choices ([`checked_options`]).
    pub options: &'a [(String, String)],
}

/// A job that failed after [`PrintService::print`] had returned ([`PrintService::take_failures`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintFailure {
    /// The job's [`PrintJob::title`].
    pub title: String,
    /// What went wrong.
    pub error: String,
}

/// Submission callable from the desktop background worker.
pub type SharedPrintFn = std::sync::Arc<dyn Fn(&PrintJob<'_>) -> Result<String, String> + Send + Sync>;

/// Printer discovery callable from a background job.
pub type SharedPrintersFn = std::sync::Arc<dyn Fn() -> Vec<Printer> + Send + Sync>;

/// Driver-option discovery callable from a background job.
pub type SharedPrinterOptionsFn = std::sync::Arc<dyn Fn(&str) -> Vec<PrinterOption> + Send + Sync>;

/// The queue and whether it takes PostScript, decided on a background job: `(resolved printer,
/// verdict)`. `None` for the verdict means the driver could not be read.
pub type SharedPostscriptFn = std::sync::Arc<dyn Fn(Option<&str>) -> (Option<String>, Option<bool>) + Send + Sync>;

/// The platform's printing ([`crate::Services::print`]).
pub trait PrintService {
    /// The printers the system knows (none: only the default one, or the browser's dialog).
    fn printers(&mut self) -> Vec<Printer>;
    /// Send `job` to its printer and return a status message. If [`opens_dialog`](Self::opens_dialog) is true,
    /// the service hands the job to a print dialog.
    fn print(&mut self, job: &PrintJob) -> Result<String, String>;
    /// Whether [`PrintService::print`] only asks for a print dialog, as the browser's does: the person may
    /// still cancel there, so `file.print` answers `printed: false` with `dialogPending: true`.
    /// A service with [`shared_print`](Self::shared_print) must return false. That path reports the spooler's result.
    fn opens_dialog(&self) -> bool {
        false
    }
    /// The jobs that failed since the last call, after `print` had returned. The app asks on every frame
    /// and shows them in the status bar.
    fn take_failures(&mut self) -> Vec<PrintFailure> {
        Vec::new()
    }
    /// Whether the service applies the job's paper keyword when printing through the driver.
    fn applies_paper(&self) -> bool {
        false
    }
    /// Whether `printer` (`None`: the default printer) has a PostScript driver. Then the job is
    /// composed as PostScript and spooled as-is, as a PostScript RIP expects:
    /// named inks such as a `CutContour` spot colour survive, where a PDF rendered through
    /// GDI/Direct2D would reach the printer as process colour. `None`: the driver could not be
    /// read, so the caller must not guess — a PDF would print a cut line instead of cutting it.
    fn uses_postscript(&mut self, _printer: Option<&str>) -> Option<bool> {
        Some(false)
    }
    /// The queue `printer` names, or the service's default queue's name when it is `None`.
    /// `file.print` resolves the destination once, so the driver it probes and the queue it spools
    /// to are the same one, even if the default printer changes meanwhile. The browser's print
    /// dialog picks its own printer, so the web keeps `None`.
    fn resolve_printer(&mut self, printer: Option<&str>) -> Option<String> {
        printer.map(str::to_string)
    }
    /// The printer's PostScript verdict when one is already known, without asking the spooler:
    /// `Some(Some(verdict))` for a cached answer, `Some(None)` when the driver is known
    /// unreadable, `None` when nothing is cached. The default `None` makes `file.print` ask
    /// [`PrintService::uses_postscript`] on its own thread, as a service without a cache must.
    fn cached_postscript(&mut self, _printer: Option<&str>) -> Option<Option<bool>> {
        None
    }
    /// The same decision, made on a background job, for a queue with no cached verdict: the
    /// desktop's spooler calls are too slow for the UI thread, so the job waits there instead.
    /// `None` (the default) keeps the decision on the UI thread.
    fn shared_postscript(&self) -> Option<SharedPostscriptFn> {
        None
    }
    /// Whether the service keeps Setup… driver settings for `printer` (`None`: any queue). A RAW
    /// PostScript job skips the driver, so those settings do not apply to it.
    fn kept_settings(&self, _printer: Option<&str>) -> bool {
        false
    }
    /// Desktop services can submit on the existing background worker; browser services stay
    /// on the UI thread to invoke their print dialog.
    fn shared_print(&self) -> Option<SharedPrintFn> {
        None
    }
    /// The printer discovery the Print dialog runs on a background job. Without one, the dialog lists
    /// [`PrintService::printers`] on the UI thread.
    fn shared_printers(&self) -> Option<SharedPrintersFn> {
        None
    }
    /// Whether the system turns a landscape page to fit the paper. macOS's print queues put
    /// each page on the paper as it is, so their jobs are written upright (`file.print`'s
    /// `forPrinter`); Windows and the browser's print dialog turn them themselves.
    fn turns_landscape(&self) -> bool {
        true
    }
    /// The driver's job options of `printer` (the paper tray, the media type…), each with its
    /// choices and the printer's current one; none where the platform has no such list (Windows,
    /// the browser). Reads the system, so call it when the printer changes, not every frame.
    fn printer_options(&mut self, _printer: &str) -> Vec<PrinterOption> {
        Vec::new()
    }
    fn shared_printer_options(&self) -> Option<SharedPrinterOptionsFn> {
        None
    }
    fn poll_printer_options(&mut self, printer: &str, _fresh: bool) -> PrinterLookup<Vec<PrinterOption>> {
        PrinterLookup::Ready(self.printer_options(printer))
    }
    /// Whether the print queue makes a job's copies ([`PrintJob::copies`]). Without it, every copy
    /// is in the PDF.
    fn makes_copies(&self) -> bool {
        false
    }
    /// Whether the service draws a job's pages in RGB, so a CMYK document is written in sRGB.
    /// Without it, the document's own CMYK colors go to the print queue.
    fn draws_in_srgb(&self) -> bool {
        false
    }
    /// Whether Setup… can open the system's printer settings.
    fn has_setup(&self) -> bool {
        false
    }
    /// Whether scripts may list this service's printers and send jobs to them once the person
    /// approves them. The browser's print dialog picks its own printer, so the web's does not.
    fn scripts_may_print(&self) -> bool {
        false
    }
    /// Setup…: open the system's settings of `printer` (`None`: the printers) → the paper and orientation changed there,
    /// where the system tells them (a Windows driver's own dialog); empty elsewhere and when nothing changed.
    fn setup(&mut self, _printer: Option<&str>) -> Result<DriverSheet, String> {
        Err("there are no printer settings to open here".into())
    }
    /// Whether [`Self::setup`] can return only once the user has closed a dialog. The app draws no frame until then.
    fn setup_waits(&self) -> bool {
        false
    }
    /// The driver's paper sizes, in its order, without waiting for a program. The dialog polls
    /// pending lookups and offers its own sizes until the driver returns a nonempty list.
    /// `fresh` is set when the dialog opens or the printer changes: the driver is read again,
    /// and a lookup still running from an earlier choice is dropped.
    fn papers(&mut self, _printer: &str, _fresh: bool) -> Papers {
        Papers::Ready(Vec::new())
    }
}

/// A driver's paper sizes, or a lookup still running on a worker.
pub type Papers = PrinterLookup<Vec<Paper>>;

/// The result of reading the driver's catalog without waiting on the UI thread.
pub enum PrinterLookup<T> {
    /// The lookup finished.
    Ready(T),
    /// Poll again on a later frame.
    Pending,
}

/// `print.printerSetup`: opens the settings of `printer` → [`sheet_json`]. No frame can write recovery copies while a dialog
/// holds the app, and the system can end the session then, so the documents that changed, or have an SVG Source draft, get
/// their copies before it opens.
pub(crate) fn printer_setup(app: &mut VectorcraftApp, printer: Option<&str>) -> Result<Value, String> {
    let waits = app.services.print.as_ref().is_some_and(|service| service.setup_waits());
    if waits {
        crate::unsaved::keep_and_go_on(app);
    }
    let service = app.services.print.as_mut().ok_or("printing isn't available here")?;
    service.setup(printer).map(|sheet| sheet_json(&sheet))
}

/// `print.printerSetup`'s answer for the paper and orientation changed in the printer's settings: `width` and `height`
/// in points for another paper, with `custom: true` for a custom size, and `landscape` for another orientation. Null when
/// neither changed.
fn sheet_json(sheet: &DriverSheet) -> Value {
    let mut out = serde_json::Map::new();
    if let Some((width, height)) = sheet.size {
        let points = |um: u32| json!(f64::from(um) * 72.0 / 25_400.0);
        out.insert("width".into(), points(width));
        out.insert("height".into(), points(height));
        if sheet.custom {
            out.insert("custom".into(), true.into());
        }
    }
    if let Some(landscape) = sheet.landscape {
        out.insert("landscape".into(), landscape.into());
    }
    if out.is_empty() { Value::Null } else { Value::Object(out) }
}

/// A paper size a printer's driver offers, or one the user saved in macOS ([`add_saved_papers`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    /// The driver's keyword for it (`Letter`, `CR80`), or its name on Windows (with its size when another
    /// size has the same name). A saved size's is CUPS's custom size and its name, tab-separated
    /// ([`Paper::saved_keyword`]).
    pub key: String,
    /// What the driver calls it (`US Letter`); the keyword when it gives no name.
    pub label: String,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
    /// Width and height in hundredths of an inch, for a paper of a Windows driver ([`windows_papers`]).
    pub hundredths: Option<(u32, u32)>,
    /// Whether the user saved it in macOS ([`add_saved_papers`]); a driver's paper otherwise.
    pub saved: bool,
}

impl Paper {
    /// Whether `self` and `other` have the same size, so that one of the dialog's own papers can stand for both in the
    /// Size list: in hundredths of an inch for two papers of a Windows driver, and in points otherwise.
    pub fn one_size_with(&self, other: &Self) -> bool {
        match (self.hundredths, other.hundredths) {
            (Some(a), Some(b)) => a == b,
            _ => (self.width, self.height) == (other.width, other.height),
        }
    }

    /// CUPS's keyword (`Custom.144x216`) for a size the user saved in macOS; `None` for a driver's paper.
    pub fn saved_keyword(&self) -> Option<&str> {
        let (keyword, _) = self.key.split_once('\t').filter(|_| self.saved)?;
        is_paper_keyword(keyword).then_some(keyword)
    }
}

/// Most sizes kept from one driver; a PPD is a text file from the printer vendor.
const MAX_PAPERS: usize = 400;
/// Longest paper label kept, in characters.
const MAX_PAPER_LABEL: usize = 128;
/// The smallest and largest paper side the print settings take (`media: custom`), in points.
const PAPER_SIDE: std::ops::RangeInclusive<f64> = vectorcraft_pdf::MIN_PAPER_SIDE..=vectorcraft_pdf::MAX_PAPER_SIDE;

/// `paper`, unless the list is full, its key is taken or a side is outside 3–14400 pt. Saved sizes have their own room, so
/// a driver's long list leaves none out.
fn push_paper(papers: &mut Vec<Paper>, paper: Paper) {
    let fits = PAPER_SIDE.contains(&paper.width) && PAPER_SIDE.contains(&paper.height);
    let full = papers.iter().filter(|p| p.saved == paper.saved).count() >= MAX_PAPERS;
    if fits && !full && papers.iter().all(|p| p.key != paper.key) {
        papers.push(Paper { label: paper.label.chars().take(MAX_PAPER_LABEL).collect(), ..paper });
    }
}

/// Add the sizes the user `saved` in macOS under Manage Custom Sizes, as (name, width, height) in points, after the
/// driver's `papers`. The same limits as [`ppd_papers`] apply. The name is in the key too, so sizes saved under two
/// names stay two choices.
pub fn add_saved_papers(papers: &mut Vec<Paper>, saved: impl IntoIterator<Item = (String, f64, f64)>) {
    for (label, width, height) in saved {
        push_paper(papers, Paper { key: format!("Custom.{width}x{height}\t{label}"), label, width, height, hundredths: None, saved: true });
    }
}

/// The paper sizes of a PPD: each `*PaperDimension` entry (`*PaperDimension CR80/CR80 Card: "153 243"`), named by
/// its own label or else by the `*PageSize` entry with the same keyword. Sizes outside 3–14400 pt, repeated keywords
/// and malformed lines are skipped.
pub fn ppd_papers(ppd: &str) -> Vec<Paper> {
    fn entry<'a>(line: &'a str, key: &str) -> Option<(&'a str, &'a str, &'a str)> {
        let rest = line.strip_prefix('*')?.strip_prefix(key)?.strip_prefix(' ')?;
        let (head, value) = rest.split_once(':')?;
        let (name, label) = head.split_once('/').map_or((head.trim(), ""), |(n, l)| (n.trim(), l.trim()));
        (!name.is_empty() && !name.contains(char::is_whitespace)).then_some((name, label, value.trim()))
    }
    let mut labels: Vec<(&str, &str)> = Vec::new();
    let mut papers: Vec<Paper> = Vec::new();
    for line in ppd.lines().map(|l| l.trim_end_matches('\r')) {
        if let Some((name, label, _)) = entry(line, "PageSize") {
            if !label.is_empty() && labels.len() < MAX_PAPERS {
                labels.push((name, label));
            }
        } else if let Some((name, label, value)) = entry(line, "PaperDimension") {
            let mut nums = value.trim_matches('"').split_whitespace().map(str::parse::<f64>);
            let (Some(Ok(width)), Some(Ok(height)), None) = (nums.next(), nums.next(), nums.next()) else { continue };
            push_paper(&mut papers, Paper { key: name.into(), label: label.into(), width, height, hundredths: None, saved: false });
        }
    }
    for p in &mut papers {
        if p.label.is_empty() {
            let label = labels.iter().find(|(n, _)| *n == p.key).map_or(p.key.as_str(), |(_, l)| l);
            p.label = label.chars().take(MAX_PAPER_LABEL).collect();
        }
    }
    papers
}

/// A paper side of `um` micrometers in hundredths of an inch. The side is cut to tenths of a millimeter before it is
/// rounded, as Windows' own printer settings give it: 104775 µm (4⅛ in) is 412, not 413.
fn paper_hundredths(um: u32) -> u32 {
    (um / 100 * 100).saturating_add(127) / 254
}

/// A paper side of `um` micrometers in points, to a hundredth of a point.
fn paper_points(um: u32) -> f64 {
    (f64::from(um) * 7200.0 / 25_400.0).round() / 100.0
}

/// The paper sizes a Windows printer's driver lists (`craft::print::windows_paper_sizes`), each as wide and high as the
/// driver gives it, so that a job on it asks for a size the driver has. The same limits as [`ppd_papers`] apply. The
/// list tells sizes apart in hundredths of an inch ([`paper_hundredths`]). A name
/// listed again with another size stays in the list, keyed by its name and size, and every size of that name
/// shows its size in inches after the name; one listed again with the same size is left out.
pub fn windows_papers(sizes: &[craft::print::WindowsPaperSize]) -> Vec<Paper> {
    let mut papers: Vec<Paper> = Vec::new();
    for size in sizes {
        let label = size.name.trim();
        if !label.is_empty() {
            let (w, h) = (paper_hundredths(size.width), paper_hundredths(size.height));
            let (width, height) = (paper_points(size.width), paper_points(size.height));
            let key = format!("{label}\t{w}x{h}");
            push_paper(&mut papers, Paper { key, label: label.into(), width, height, hundredths: Some((w, h)), saved: false });
        }
    }
    // Sizes that share a name show their size in inches after it.
    // A shown name that is still another paper's gets a number after it.
    let names: Vec<String> = papers.iter().map(|p| p.key.split('\t').next().unwrap_or_default().to_string()).collect();
    let inches = |hundredths: u32| f64::from(hundredths) / 100.0;
    for i in 0..papers.len() {
        if names.iter().filter(|n| **n == names[i]).count() < 2 {
            papers[i].key = names[i].clone();
            continue;
        }
        let Some((w, h)) = papers[i].hundredths else { continue };
        let suffix = format!(" ({} x {} {})", inches(w), inches(h), tl!("in"));
        let with_suffix = |suffix: &str| {
            let name: String = names[i].chars().take(MAX_PAPER_LABEL.saturating_sub(suffix.chars().count())).collect();
            format!("{name}{suffix}")
        };
        let shown = |label: &str| {
            papers.iter().enumerate().any(|(j, q)| j != i && q.label.chars().take(MAX_PAPER_LABEL).eq(label.chars().take(MAX_PAPER_LABEL)))
        };
        let mut label = with_suffix(&suffix);
        let mut n = 2;
        while shown(&label) && n < MAX_PAPERS + 2 {
            label = with_suffix(&format!("{suffix} {n}"));
            n += 1;
        }
        papers[i].label = label.chars().take(MAX_PAPER_LABEL).collect();
    }
    papers
}

/// The paper sizes of a queue that has no local PPD, from `lpoptions -p NAME -l` (`PageSize/Media Size: *Letter A4
/// na_legal_8.5x14in`), which asks the queue's server: each choice of its `PageSize` or `media` line, sized by a PWG
/// self-describing name (`iso_a4_210x297mm`, `na_letter_8.5x11in`) or by one of the dialog's own paper names. Custom
/// sizes (`Custom.WxH`), keywords of unknown size and the limits of [`ppd_papers`] are left out.
pub fn lpoptions_papers(out: &str) -> Vec<Paper> {
    let mut papers: Vec<Paper> = Vec::new();
    for line in out.lines() {
        let Some((head, choices)) = line.trim_end_matches('\r').split_once(':') else { continue };
        let key = head.split('/').next().unwrap_or_default().trim();
        if !key.eq_ignore_ascii_case("PageSize") && !key.eq_ignore_ascii_case("media") {
            continue;
        }
        for choice in choices.split_whitespace().map(|c| c.trim_start_matches('*')) {
            if !is_paper_keyword(choice) || choice.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("custom.")) {
                continue;
            }
            let size = pwg_size(choice).or_else(|| cups_b_size(choice)).or_else(|| Media::from_name(choice).and_then(Media::size));
            if let Some((width, height)) = size {
                push_paper(&mut papers, Paper { key: choice.into(), label: choice.into(), width, height, hundredths: None, saved: false });
            }
        }
    }
    papers
}

/// The IPP URI of the queue `printer` on the CUPS scheduler `server` (`CUPS_SERVER` or a `ServerName`: `host`,
/// `host:port`, `host:port/version=1.1`; `None` or empty for this machine's). `None` for a domain-socket server (a path),
/// which `ipptool` can't reach by URI. A server named without a port of its own gets `port` (from [`ipp_port`]) when
/// there is one; a bracketed IPv6 host (`[::1]`) has a port only after its `]`. With no server named, the URI is
/// `localhost` on the IPP default port, for a CUPS that reaches its own scheduler through its domain socket; a caller
/// whose CUPS has no socket names `localhost` to get `port`. The queue name is percent-encoded.
pub fn ipp_queue_uri(server: Option<&str>, port: Option<u16>, printer: &str) -> Option<String> {
    let named = server.map(str::trim).filter(|s| !s.is_empty());
    let port = if named.is_some() { port } else { None };
    let server = named.unwrap_or("localhost");
    if server.starts_with('/') || printer.is_empty() {
        return None;
    }
    let host = server.split('/').next().unwrap_or_default();
    if host.is_empty() || host.contains(['@', '?', '#', ' ']) {
        return None;
    }
    let mut name = String::new();
    for b in printer.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            name.push(char::from(b));
        } else {
            name.push_str(&format!("%{b:02X}"));
        }
    }
    let (host, suffix) = if host.starts_with('[') {
        (host, "")
    } else {
        host.rsplit_once(':')
            .filter(|(_, last)| last.starts_with(|c: char| c.is_ascii_digit()))
            .map_or((host, ""), |(name, _)| host.split_at(name.len()))
    };
    let has_port =
        !suffix.is_empty() || host.strip_prefix('[').and_then(|rest| rest.split_once(']')).is_some_and(|(_, after)| after.starts_with(':'));
    let host = if !host.starts_with('[') && host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let host = host.replace('%', "%25");
    let port = match port {
        Some(port) if !has_port => format!(":{port}"),
        _ => String::new(),
    };
    Some(format!("ipp://{host}{suffix}{port}/printers/{name}"))
}

/// The server CUPS reaches for `server` (`CUPS_SERVER` or a `ServerName`) when `IPP_PORT` gives `port`: a server
/// named without a port of its own gets `port`, before any `/version=` suffix, and a bare IPv6 address gets brackets
/// around it. A domain socket (a path), a server with a port, and any server when `port` is `None` stay as named.
pub fn server_with_ipp_port(server: &str, port: Option<u16>) -> String {
    let Some(port) = port else { return server.to_string() };
    if server.starts_with('/') {
        return server.to_string();
    }
    let (host, suffix) = server.find('/').map_or((server, ""), |at| server.split_at(at));
    let host = match host.strip_prefix('[') {
        Some(rest) if rest.split_once(']').is_some_and(|(_, after)| after.starts_with(':')) => return server.to_string(),
        Some(_) => host.to_string(),
        None if is_bare_ipv6(host) => format!("[{host}]"),
        None if host.contains(':') || host.is_empty() => return server.to_string(),
        None => host.to_string(),
    };
    format!("{host}:{port}{suffix}")
}

/// Whether `host` is an IPv6 address without brackets and without a port. CUPS (`cupsSetServer`) reads the text
/// after the last `:` of an unbracketed server as its port when it starts with a digit, so `::1` and `2001:db8::1`
/// are a host and a port there; an address whose last group starts with a letter (`fd00::cafe`) is the whole host,
/// and a URI needs it in brackets.
fn is_bare_ipv6(host: &str) -> bool {
    !host.starts_with('[')
        && host.matches(':').count() > 1
        && !host.rsplit_once(':').is_some_and(|(_, last)| last.starts_with(|c: char| c.is_ascii_digit()))
}

/// The port CUPS clients use for a server named without one, from the value of `IPP_PORT`: `None` when it is unset,
/// empty or not a port number from 1 to 65535.
pub fn ipp_port(value: Option<&str>) -> Option<u16> {
    value.and_then(|v| v.trim().parse::<u16>().ok()).filter(|p| *p != 0)
}

/// The size in points of a CUPS PPD keyword for a B size: `B4` and `B5` are the JIS sizes, `ISOB4` and `ISOB5` the ISO
/// ones.
fn cups_b_size(keyword: &str) -> Option<(f64, f64)> {
    let mm = match keyword.to_ascii_uppercase().as_str() {
        "B4" => (257.0, 364.0),
        "B5" => (182.0, 257.0),
        "ISOB4" => (250.0, 353.0),
        "ISOB5" => (176.0, 250.0),
        _ => return None,
    };
    Some((mm.0 * 72.0 / 25.4, mm.1 * 72.0 / 25.4))
}

/// The paper sizes of a queue that serves no PPD at all, from the `media-supported` line of `ipptool -tv URI
/// get-printer-attributes.test` (`media-supported (1setOf keyword) = na_letter_8.5x11in,iso_a4_210x297mm`): each PWG
/// self-describing name, sized by its name. Custom ranges (`custom_min_…`, `custom_max_…`) and the limits of
/// [`ppd_papers`] are left out.
pub fn ipp_papers(out: &str) -> Vec<Paper> {
    let mut papers: Vec<Paper> = Vec::new();
    for line in out.lines() {
        let Some((head, values)) = line.trim_end_matches('\r').split_once('=') else { continue };
        if head.split_whitespace().next() != Some("media-supported") {
            continue;
        }
        for name in values.split(',').map(str::trim) {
            if !is_paper_keyword(name) || name.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("custom_")) {
                continue;
            }
            if let Some((width, height)) = pwg_size(name) {
                push_paper(&mut papers, Paper { key: name.into(), label: name.into(), width, height, hundredths: None, saved: false });
            }
        }
    }
    papers
}

/// The size in points a PWG 5101.1 self-describing media name ends with (`_8.5x11in`, `_210x297mm`).
fn pwg_size(name: &str) -> Option<(f64, f64)> {
    let dims = name.rsplit('_').next()?;
    let (dims, scale) = if let Some(d) = dims.strip_suffix("mm") { (d, 72.0 / 25.4) } else { (dims.strip_suffix("in")?, 72.0) };
    let (w, h) = dims.split_once('x')?;
    let (w, h) = (w.parse::<f64>().ok()?, h.parse::<f64>().ok()?);
    (w.is_finite() && h.is_finite()).then_some((w * scale, h * scale))
}

/// `print.printers`: the system's printers, and what the print service offers.
pub fn printers(app: &mut VectorcraftApp) -> Value {
    let (printers, setup) = app.services.print.as_mut().map(|s| (s.printers(), s.has_setup())).unwrap_or_default();
    let printers: Vec<Value> = printers.iter().map(|p| json!({ "name": p.name, "default": p.default })).collect();
    json!({ "printers": printers, "service": app.services.print.is_some(), "setup": setup })
}

/// `print.printerOptions`: the driver options of `printer` (default: the system's default printer).
pub fn printer_options(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let service = app.services.print.as_mut().ok_or("printing isn't available here")?;
    let name = p.get("printer").and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_string);
    let Some(name) = name.or_else(|| default_printer(service.as_mut())) else {
        return Ok(json!({ "printer": null, "options": [] }));
    };
    let options: Vec<Value> = service.printer_options(&name).iter().map(option_json).collect();
    Ok(json!({ "printer": name, "options": options }))
}

/// The system's default printer's name, if the print service names one.
fn default_printer(service: &mut dyn PrintService) -> Option<String> {
    marked_default(service.printers())
}

fn marked_default(list: Vec<Printer>) -> Option<String> {
    list.into_iter().find(|p| p.default && !p.name.is_empty()).map(|p| p.name)
}

/// A driver option as automation and the Print dialog read it.
pub(crate) fn option_json(o: &PrinterOption) -> Value {
    let choices: Vec<Value> = o.choices.iter().map(|(k, l)| json!({ "choice": k, "label": l })).collect();
    json!({ "key": o.key, "label": o.label, "group": o.group, "choices": choices, "default": o.default })
}

/// The driver options a job sends ([`checked_options`]).
#[derive(Default)]
pub struct CheckedOptions {
    /// Each option the printer offers, with its choice (keyword, choice).
    pub send: Vec<(String, String)>,
    /// The keywords the printer doesn't offer, left out of the job.
    pub ignored: Vec<String>,
}

/// The driver options `chosen` (keyword → choice) that go to a printer offering `offered`: each
/// option it offers with its choice, and the keywords it doesn't offer, which stay out of the job
/// (a preset made for another printer). A choice the printer's option doesn't have is refused,
/// naming the choices it has; an empty choice leaves the option to the printer.
pub fn checked_options(printer: &str, offered: &[PrinterOption], chosen: &serde_json::Map<String, Value>) -> Result<CheckedOptions, String> {
    let (mut send, mut ignored) = (Vec::new(), Vec::new());
    for (key, value) in chosen {
        let value = value.as_str().ok_or_else(|| format!("printerOptions.{key}: a choice's keyword is text"))?;
        // An empty choice leaves the option to the printer, whether it offers the option or not.
        if value.is_empty() {
            continue;
        }
        let Some(option) = offered.iter().find(|o| o.key == *key) else {
            ignored.push(key.clone());
            continue;
        };
        if !option.choices.iter().any(|(c, _)| c == value) {
            let choices: Vec<&str> = option.choices.iter().map(|(c, _)| c.as_str()).filter(|c| !c.is_empty()).collect();
            return Err(format!("{printer} has no choice `{value}` for {key} ({}): {}", option.label, choices.join(", ")));
        }
        send.push((key.clone(), value.to_string()));
    }
    Ok(CheckedOptions { send, ignored })
}

/// The printers a script run may print to: the print service's, by name, when it lets scripts
/// print; `None` otherwise.
pub fn script_printers(app: &mut VectorcraftApp) -> Option<Printers> {
    let service = app.services.print.as_mut().filter(|s| s.scripts_may_print())?;
    let (for_printer, spooler_copies, draws_in_srgb) = (!service.turns_landscape(), service.makes_copies(), service.draws_in_srgb());
    let printers = Printers::new(service.printers().into_iter().map(|p| (p.name, p.default)), for_printer);
    Some(printers.with_spooler_copies(spooler_copies).with_srgb_drawing(draws_in_srgb))
}

/// Runs the engine command `id`. A `script.run`, or a `script.startup.run` whose reason is not
/// `launch`, started here lists the printers its first run may print to ([`script_printers`]), and
/// only that run lists them; the runs `script.startup.run` queues list the same printers as they
/// start ([`crate::script_runs::poll`]). The startup scripts run at launch list no printers, so the
/// first window does not wait on the print service. The first run started here also gets the
/// workspaces it may change ([`crate::workspaces::for_script`]), at launch too.
pub(crate) fn execute_listing_printers(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    let lists = id == "script.run" || (id == "script.startup.run" && params.get("reason").and_then(Value::as_str) != Some("launch"));
    let listed = if lists { script_printers(app) } else { None };
    app.session.script_printers = listed.clone();
    if matches!(id, "script.run" | "script.startup.run") && !app.session.script_running() {
        app.session.script_workspaces = Some(crate::workspaces::for_script(app));
    }
    let r = app.session.execute(id, params).map_err(|e| e.to_string());
    app.session.script_printers = None;
    app.session.script_workspaces = None;
    // A run that went to its end here, not frame by frame, left its changes. Nothing else could
    // change the workspaces meanwhile.
    crate::workspaces::apply_script_changes(app);
    if id == "script.startup.run" && r.is_ok() {
        app.queued_script_printers = listed.filter(|_| app.session.script_running());
    }
    r
}

/// The error for a script's jobs when the print service does not let scripts print.
const NO_SCRIPT_PRINTING: &str = "Printing from scripts is not available here: the script's print jobs were not sent";

/// The start of the status line for a script's print jobs that the desktop's worker failed to send.
const SCRIPT_PRINT_FAILED: &str = "Printing from a script failed";

/// Sends the jobs a script prepared, which the person approved, each to its printer. Every printer
/// must still be one the service lists, by its exact name, or no job is sent. When the desktop's
/// worker sends them all, the status bar drops the failures of batches that failed before these
/// were submitted and keeps its other hover notes; it shows a failure reported since then, or else
/// the last job's note. → `{sent}`, or
/// `{background: true}` while the desktop's worker sends them.
pub(crate) fn send_script_prints(app: &mut VectorcraftApp, jobs: Vec<PreparedPrint>) -> Result<Value, String> {
    let service = app.services.print.as_mut().filter(|s| s.scripts_may_print()).ok_or(NO_SCRIPT_PRINTING)?;
    let listed: Vec<String> = service.printers().into_iter().map(|p| p.name).collect();
    if let Some(gone) = jobs.iter().find(|j| !listed.contains(&j.printer)) {
        return Err(format!("The printer {} is no longer installed: the script's print jobs were not sent", gone.printer));
    }
    let count = jobs.len();
    if let Some(submit) = service.shared_print() {
        let failed_before = app.ui.script_print_failures;
        return crate::background::run(
            app,
            true,
            "Printing from a script".into(),
            None,
            move |_| send_each(&mut |job| submit(job), &jobs).map(|notes| json!({ "notes": notes })),
            move |app, result| {
                let notes = result.inspect_err(|e| {
                    app.ui.script_print_failures = app.ui.script_print_failures.wrapping_add(1);
                    let failure = format!("{SCRIPT_PRINT_FAILED}: {e}");
                    let mut failures = std::mem::take(&mut app.ui.script_print_failure_notes);
                    let mut kept = app
                        .ui
                        .status_notes
                        .take()
                        .filter(|(status, notes)| *status == app.ui.status || notes.iter().any(|n| n.starts_with(SCRIPT_PRINT_FAILED)))
                        .map(|(_, notes)| notes)
                        .unwrap_or_else(|| {
                            failures.clear();
                            app.ui.status_startup_note_text.clear();
                            Vec::new()
                        });
                    if failures.len() >= 64 {
                        let (_, index) = failures.remove(0);
                        if kept.get(index).is_some_and(|n| n.starts_with(SCRIPT_PRINT_FAILED)) {
                            kept.remove(index);
                            app.ui.remove_note_slot(index);
                        }
                        for (_, i) in &mut failures {
                            if *i > index {
                                *i -= 1;
                            }
                        }
                    }
                    for (_, i) in &mut failures {
                        *i += 1;
                    }
                    kept.insert(0, failure.clone());
                    app.ui.insert_note_slot(0);
                    failures.push((app.ui.script_print_failures, 0));
                    show_with_kept_notes(app, failure, kept);
                    app.ui.script_print_failure_notes = failures;
                })?;
                let noted = app.ui.status_notes.as_ref().is_some_and(|(_, notes)| notes.iter().any(|n| n.starts_with(SCRIPT_PRINT_FAILED)));
                if !noted {
                    app.ui.script_print_failure_notes.clear();
                    if !app.ui.status.starts_with(SCRIPT_PRINT_FAILED) {
                        let note = notes["notes"].as_array().and_then(|n| n.last()).and_then(Value::as_str).unwrap_or_default().to_string();
                        let shown = app
                            .ui
                            .status_notes
                            .as_ref()
                            .filter(|(status, notes)| *status == app.ui.status && !notes.is_empty())
                            .map(|(_, notes)| notes.clone());
                        match shown {
                            Some(mut kept) => {
                                if !note.is_empty() {
                                    if kept.len() > 1 && kept.first() == app.ui.script_print_receipt.as_ref() {
                                        kept.remove(0);
                                        app.ui.remove_note_slot(0);
                                    }
                                    kept.insert(0, note.clone());
                                    app.ui.insert_note_slot(0);
                                    app.ui.script_print_receipt = Some(note);
                                }
                                if let Some(first) = kept.first().cloned() {
                                    show_with_kept_notes(app, first, kept);
                                }
                            }
                            None => app.status(note),
                        }
                    }
                    return Ok(json!({ "sent": count }));
                }
                let mut kept = app.ui.status_notes.take().map(|(_, notes)| notes).unwrap_or_default();
                let mut failures = std::mem::take(&mut app.ui.script_print_failure_notes);
                let mut stale: Vec<usize> = failures.iter().filter(|(id, _)| *id <= failed_before).map(|(_, i)| *i).collect();
                failures.retain(|(id, _)| *id > failed_before);
                stale.sort_unstable();
                for index in stale.into_iter().rev() {
                    if !kept.get(index).is_some_and(|n| n.starts_with(SCRIPT_PRINT_FAILED)) {
                        continue;
                    }
                    kept.remove(index);
                    app.ui.remove_note_slot(index);
                    for (_, i) in &mut failures {
                        if *i > index {
                            *i -= 1;
                        }
                    }
                }
                if let Some(failure) = kept.iter().find(|n| n.starts_with(SCRIPT_PRINT_FAILED)).cloned() {
                    show_with_kept_notes(app, failure, kept);
                } else {
                    let note = notes["notes"].as_array().and_then(|n| n.last()).and_then(Value::as_str).unwrap_or_default().to_string();
                    if !note.is_empty() && !kept.is_empty() {
                        if kept.first() == app.ui.script_print_receipt.as_ref() {
                            kept.remove(0);
                            app.ui.remove_note_slot(0);
                        }
                        if !kept.is_empty() {
                            kept.insert(0, note.clone());
                            app.ui.insert_note_slot(0);
                            app.ui.script_print_receipt = Some(note.clone());
                        }
                    }
                    match kept.first().cloned() {
                        Some(first) => show_with_kept_notes(app, first, kept),
                        None => app.status(note),
                    }
                }
                app.ui.script_print_failure_notes = failures;
                Ok(json!({ "sent": count }))
            },
        );
    }
    let notes = send_each(&mut |job| service.print(job), &jobs)?;
    app.status(notes.last().cloned().unwrap_or_default());
    Ok(json!({ "sent": count }))
}

/// Gives each of `jobs` to `submit`, in order, stopping at the first that fails. → what each one
/// gave, or the error, which says how many were sent before it.
fn send_each(submit: &mut dyn FnMut(&PrintJob<'_>) -> Result<String, String>, jobs: &[PreparedPrint]) -> Result<Vec<String>, String> {
    let mut notes = Vec::new();
    for (sent, job) in jobs.iter().enumerate() {
        let &PreparedPrint { copies, collate, .. } = job;
        match submit(&PrintJob {
            printer: Some(&job.printer),
            title: &job.title,
            pdf: &job.pdf,
            copies,
            collate,
            paper: None,
            postscript: None,
            direct_pdf: false,
            options: &[],
        }) {
            Ok(note) => notes.push(note),
            Err(e) if sent == 0 => return Err(e),
            Err(e) => return Err(format!("{e} ({sent} of {} print jobs were sent)", jobs.len())),
        }
    }
    Ok(notes)
}

/// `file.print`'s `paper`: the printer driver's keyword for the paper (absent: none). Anything but printable
/// ASCII without spaces, `,`, `/`, `:`, `=`, `"`, `'` or `\`, up to 64 characters, null included, is an error.
fn paper_param(p: &Value) -> Result<Option<String>, String> {
    match p.get("paper") {
        None => Ok(None),
        Some(Value::String(k)) if is_paper_keyword(k) => Ok(Some(k.clone())),
        Some(v) => Err(format!("paper must be a printer driver's paper keyword, such as `Letter` or `CR80`, not {v}")),
    }
}

/// A driver's paper keyword: 1 to 64 printable ASCII characters other than space, `,`, `/`, `:`, `=`, `"`, `'` and `\`.
pub fn is_paper_keyword(k: &str) -> bool {
    !k.is_empty() && k.len() <= 64 && k.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b',' | b'/' | b':' | b'=' | b'"' | b'\'' | b'\\'))
}

/// The note a PostScript job's result gives when the queue's driver settings were dropped: a RAW
/// job skips the driver, so Setup… and Printer Options cannot apply.
const POSTSCRIPT_DROPS_SETTINGS: &str = "the printer's Setup… settings and Printer Options do not apply to a PostScript job";

/// The Print dialog's Send as PostScript setting: the job's settings, else its preset's, else the
/// document's kept print settings.
fn send_as_postscript(app: &mut VectorcraftApp, p: &Value) -> bool {
    if let Some(on) = p.pointer("/settings/sendAsPostscript").and_then(Value::as_bool) {
        return on;
    }
    if let Some(name) = p.get("preset").and_then(Value::as_str) {
        // A preset replaces the document's settings; an unknown one is the engine's error, so its
        // setting is false here rather than falling back to the document's.
        return app.session.print_preset_settings(name).is_some_and(|settings| settings.send_as_postscript);
    }
    app.session.active().and_then(|state| state.doc.print_setup.as_ref()).and_then(|settings| settings["sendAsPostscript"].as_bool()).unwrap_or(false)
}

/// Whether the job goes as PostScript, from Send as PostScript and the queue's cached verdict:
/// `Some` is the answer; `None` means the worker decides, with the returned [`SharedPostscriptFn`].
fn postscript_choice(
    app: &mut VectorcraftApp,
    printer: &mut Option<String>,
    p: &Value,
    direct_pdf: bool,
    format_given: bool,
) -> (Option<bool>, Option<SharedPostscriptFn>) {
    if !send_as_postscript(app, p) || direct_pdf || format_given {
        return (Some(false), None);
    }
    let Some(service) = app.services.print.as_mut() else {
        return (Some(false), None);
    };
    match service.cached_postscript(printer.as_deref()) {
        Some(Some(verdict)) => (Some(verdict), None),
        // No verdict, or a failed one: probe again on the worker.
        Some(None) | None => {
            let decide = service.shared_postscript();
            if decide.is_some() {
                (None, decide)
            } else {
                if let Some(name) = service.resolve_printer(printer.as_deref()) {
                    *printer = Some(name);
                }
                (service.uses_postscript(printer.as_deref()), None)
            }
        }
    }
}

/// The PDF and PostScript requests for `q`: the PDF copy carries the document's ink numbers and
/// the queue's copies, while a PostScript copy carries neither (the engine refuses both there).
fn print_requests(q: &Value, direct_pdf: bool, spool_postscript: bool, srgb: bool, makes_copies: bool) -> (Value, Value) {
    let mut q_pdf = q.clone();
    if q_pdf.get("documentColors").is_none() {
        if direct_pdf {
            q_pdf["documentColors"] = json!("device");
        } else if srgb {
            q_pdf["documentColors"] = json!("srgb");
        }
    }
    if !direct_pdf && makes_copies {
        q_pdf["spoolerCopies"] = json!(true);
    }
    let mut q_postscript = q.clone();
    if !spool_postscript {
        q_postscript["format"] = json!("postscript");
    }
    if let Some(params) = q_postscript.as_object_mut() {
        params.remove("documentColors");
        params.remove("spoolerCopies");
    }
    (q_pdf, q_postscript)
}

/// The job's driver options: the engine reply's, else the request's (a PostScript reply carries
/// none, and its note says the options do not apply).
fn requested_options(reply: &mut Value, q: &Value) -> serde_json::Map<String, Value> {
    let from_reply = reply.as_object_mut().and_then(|o| o.remove("printerOptions")).and_then(|o| o.as_object().cloned()).unwrap_or_default();
    if from_reply.is_empty() { q.pointer("/settings/printerOptions").and_then(Value::as_object).cloned().unwrap_or_default() } else { from_reply }
}

/// What the worker needs to compose a job whose format is known, or both copies to choose from.
struct SpoolChoice<'a> {
    cold: bool,
    postscript: bool,
    q_pdf: &'a Value,
    q_postscript: &'a Value,
    decide: Option<&'a SharedPostscriptFn>,
    printer: &'a Option<String>,
}

/// The job the worker composes: the PostScript or PDF copy when the verdict is known, or both when
/// the worker must choose.
fn deferred_job(app: &mut VectorcraftApp, choice: SpoolChoice<'_>, preview: Option<&PreviewArtwork>) -> Result<(Value, SpoolJob), String> {
    if choice.cold {
        // No verdict yet: the worker composes the copy its driver reads, so the UI waits for
        // nothing. The PDF reply fills the automation reply's pages and warnings.
        let (pdf_task, reply) = app.session.prepare_print(choice.q_pdf, preview).map_err(|e| e.to_string())?;
        let (ps_task, _) = app.session.prepare_print(choice.q_postscript, preview).map_err(|e| e.to_string())?;
        let decide = choice.decide.cloned().ok_or("the print driver of the default printer could not be read")?;
        Ok((reply, SpoolJob::Either { postscript: Box::new(ps_task), pdf: Box::new(pdf_task), decide, printer: choice.printer.clone() }))
    } else {
        let chosen = if choice.postscript { choice.q_postscript } else { choice.q_pdf };
        let (task, reply) = app.session.prepare_print(chosen, preview).map_err(|e| e.to_string())?;
        Ok((reply, SpoolJob::Prepared(Box::new(task))))
    }
}

/// A job on its way to a printer.
enum SpoolJob {
    /// The document as it was when the command ran, which the worker composes.
    Prepared(Box<PrintTask>),
    /// A queue whose driver's verdict is not known yet: the worker picks the PostScript task when
    /// its driver reads PostScript, and the PDF task otherwise, so the UI waits for nothing.
    Either {
        postscript: Box<PrintTask>,
        pdf: Box<PrintTask>,
        decide: SharedPostscriptFn,
        printer: Option<String>,
    },
    Composed(SpoolPages),
}

/// The composed pages of a job, with what the print queue makes of them.
struct SpoolPages {
    /// The PDF or PostScript bytes.
    data: Vec<u8>,
    /// Whether `data` is PostScript (then it is sent as the job's PostScript).
    postscript: bool,
    copies: u32,
    collate: bool,
    /// The warnings a job gave when it was composed after the command's reply.
    warnings: Vec<String>,
    /// The queue the worker resolved when it chose the format; `None`: the caller's printer.
    printer: Option<String>,
}

impl SpoolPages {
    /// `data` with the copies the engine's `reply` leaves to the print queue.
    fn new(data: Vec<u8>, reply: &Value) -> Self {
        let copies = reply.get("copies").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
        Self {
            postscript: reply["format"].as_str() == Some("postscript"),
            data,
            copies,
            collate: reply.get("collate").and_then(Value::as_bool).unwrap_or(true),
            warnings: Vec::new(),
            printer: None,
        }
    }
}

impl SpoolJob {
    fn compose(self) -> Result<SpoolPages, String> {
        match self {
            Self::Composed(pages) => Ok(pages),
            Self::Prepared(task) => Self::composed(*task),
            Self::Either { postscript, pdf, decide, printer } => {
                let (name, verdict) = decide(printer.as_deref());
                let verdict = verdict.ok_or_else(|| {
                    format!(
                        "the print driver of {} could not be read, so the job was not sent: try printing again, or turn off Send as PostScript to print through the driver",
                        name.as_deref().unwrap_or("the default printer")
                    )
                })?;
                let mut pages = Self::composed(if verdict { *postscript } else { *pdf })?;
                pages.printer = name;
                Ok(pages)
            }
        }
    }

    fn composed(task: PrintTask) -> Result<SpoolPages, String> {
        let composed = task.compose().map_err(|e| e.to_string())?;
        let data = composed.bytes.ok_or("the print job has no data")?;
        Ok(SpoolPages { warnings: io::notes_of(&composed.reply), ..SpoolPages::new(data, &composed.reply) })
    }
}

/// `file.print` with settings: print the active document with `settings` (over the document's, or
/// over those of the print preset `preset` names) on `printer` (default: the system's default), or
/// save the job as a PDF at `path` (else a picked file, the web downloads it) with `toFile`, a
/// `path` or no print service. PostScript is saved the same way, with `level`, `dataFormat`, and `flattenerPreset`.
/// An explicit `format` takes precedence over the path suffix.
pub fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    run_with_preview(app, p, None)
}

/// Refuses a `printer` name for a job that a print dialog takes ([`PrintService::opens_dialog`]): the person picks it there.
fn check_dialog_printer(app: &VectorcraftApp, p: &Value, to_file: bool) -> Result<(), String> {
    if !to_file
        && p.get("printer").and_then(Value::as_str).is_some_and(|name| !name.is_empty())
        && app.services.print.as_ref().is_some_and(|s| s.opens_dialog())
    {
        return Err("The browser's print dialog picks the printer: leave `printer` out.".into());
    }
    Ok(())
}

pub(crate) fn run_with_preview(app: &mut VectorcraftApp, p: &Value, preview: Option<&PreviewArtwork>) -> Result<Value, String> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let path = p.get("path").and_then(Value::as_str);
    let postscript = to_postscript("file.print", p.get("format"), path).map_err(|err| err.to_string())?;
    let to_file = p.get("toFile").and_then(Value::as_bool).unwrap_or(false) || path.is_some() || postscript;
    let paper = paper_param(p)?;
    let direct_pdf = p.get("directPdf").and_then(Value::as_bool).unwrap_or(false);
    if paper.is_some() && (to_file || direct_pdf || !app.services.print.as_ref().is_some_and(|s| s.applies_paper())) {
        return Err("The print service cannot apply a paper keyword for this job.".into());
    }
    check_dialog_printer(app, p, to_file)?;
    io::export::check_loss_answer(app, p, "file.print", false)?;
    let mut q = json!({});
    for k in ["preset", "settings", "format", "level", "dataFormat", "flattenerPreset", "documentColors", "maxPages"] {
        // An explicit null `maxPages` goes on, so the engine rejects it instead of printing every page.
        if let Some(v) = p.get(k).filter(|v| !v.is_null() || k == "maxPages") {
            q[k] = v.clone();
        }
    }
    // A list of files in a saved step accepts nothing here, as in any print job.
    if let Some(v) = p.get("acknowledgeLoss").filter(|v| v.is_boolean()) {
        q["acknowledgeLoss"] = v.clone();
    }
    // The app decides `forPrinter` itself. The engine refuses a value that is not true or false.
    if !app.session.replaying()
        && let Some(v) = p.get("forPrinter").filter(|v| !v.is_boolean())
    {
        q["forPrinter"] = v.clone();
    }
    // `printerOptions` beside the settings: over the settings' own, for this job.
    match p.get("printerOptions") {
        None | Some(Value::Null) => {}
        Some(Value::Object(over)) => {
            // Only a missing settings or printerOptions is made: any other value is refused, not replaced.
            match q.get("settings") {
                None => q["settings"] = json!({}),
                Some(Value::Object(_)) => {}
                Some(_) => return Err("settings must be an object".into()),
            }
            match q["settings"].get("printerOptions") {
                None | Some(Value::Null) => q["settings"]["printerOptions"] = json!({}),
                Some(Value::Object(_)) => {}
                Some(_) => return Err("settings.printerOptions must be an object: {InputSlot: \"Tray2\", …}".into()),
            }
            for (k, v) in over {
                q["settings"]["printerOptions"][k] = v.clone();
            }
        }
        Some(_) => return Err("printerOptions must be an object: {InputSlot: \"Tray2\", …}".into()),
    }
    if postscript {
        // The path is taken off before the engine runs: it can't tell the format from it.
        q["format"] = json!("postscript");
    }
    if to_file || app.services.print.is_none() {
        return io::export::write_output(
            app,
            "file.print",
            if postscript { "ps" } else { "pdf" },
            q,
            io::export::OutputPath::plain(path.map(str::to_owned)),
            preview,
            move |app, path, mut v| {
                let mut status = io::save::saved_status(&path, &v);
                if !to_file {
                    status.push_str(" (printing isn't available here: the job was saved as a PDF)");
                }
                io::show_with_notes(app, status, io::notes_of(&v));
                v["path"] = json!(path);
                v["printed"] = json!(false);
                Ok(v)
            },
        );
    }
    // The worker that sends the job also composes it. `maxPages` answers with the pages, and a
    // recorded step is one that worked, so those jobs are composed first.
    let deferred = q.get("maxPages").is_none()
        && app.ui.recording.is_none()
        && crate::background::has_worker(app)
        && app.services.print.as_ref().is_some_and(|s| s.shared_print().is_some());
    let mut printer = s("printer").filter(|n| !n.is_empty());
    let format_given = p.get("format").is_some_and(|v| !v.is_null());
    let (mut capability, mut decide_on_worker) = postscript_choice(app, &mut printer, p, direct_pdf, format_given);
    // A job composed before the worker (maxPages, a recording, no worker) asks here instead.
    if capability.is_none() && !deferred {
        let (name, verdict) = decide_on_worker.take().map(|decide| decide(printer.as_deref())).unwrap_or((printer.clone(), None));
        printer = name.or(printer);
        capability = Some(verdict.ok_or_else(|| {
            format!(
                "the print driver of {} could not be read, so the job was not sent: try printing again, or turn off Send as PostScript to print through the driver",
                printer.as_deref().unwrap_or("the default printer")
            )
        })?);
    }
    let spool_postscript = capability == Some(true);
    if spool_postscript {
        q["format"] = json!("postscript");
    }
    if q.get("forPrinter").is_none() && app.services.print.as_ref().is_some_and(|s| !s.turns_landscape()) {
        q["forPrinter"] = json!(true);
    }
    // A printer that interprets the PDF itself gets the document's own ink numbers; a PostScript
    // job gets neither that nor the queue's copies (the engine refuses both there).
    let srgb = app.services.print.as_ref().is_some_and(|s| s.draws_in_srgb());
    let makes_copies = app.services.print.as_ref().is_some_and(|s| s.makes_copies());
    let (q_pdf, q_postscript) = print_requests(&q, direct_pdf, spool_postscript, srgb, makes_copies);
    let (mut v, job) = if deferred {
        let choice = SpoolChoice {
            cold: capability.is_none(),
            postscript: spool_postscript,
            q_pdf: &q_pdf,
            q_postscript: &q_postscript,
            decide: decide_on_worker.as_ref(),
            printer: &printer,
        };
        deferred_job(app, choice, preview)?
    } else {
        let chosen = if spool_postscript { &q_postscript } else { &q_pdf };
        let mut v = match preview {
            Some(preview) => app.session.execute_print_preview(chosen, preview),
            None => app.session.execute("file.print", chosen),
        }
        .map_err(|e| e.to_string())?;
        // A job past `maxPages` is not composed: the reply is `{pages, format}` and nothing is sent.
        if chosen.get("maxPages").is_some() && v.get("dataBase64").is_none() {
            return Ok(v);
        }
        let data = v.as_object_mut().and_then(|o| o.remove("dataBase64"));
        let data = data.as_ref().and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or("the print job has no data")?;
        let pages = SpoolPages::new(data, &v);
        (v, SpoolJob::Composed(pages))
    };
    let title = app.session.active().map(|d| d.title()).unwrap_or_default();
    let warnings = io::notes_of(&v);
    let service = app.services.print.as_mut().ok_or("no print service")?;
    // The driver options go to the queue as the printer offers them.
    let mut chosen = match &job {
        SpoolJob::Prepared(task) => task.printer_options().iter().map(|(key, choice)| (key.clone(), json!(choice))).collect(),
        SpoolJob::Either { pdf, .. } => pdf.printer_options().iter().map(|(key, choice)| (key.clone(), json!(choice))).collect(),
        SpoolJob::Composed(_) => requested_options(&mut v, &q),
    };
    chosen.retain(|_, value| value.as_str() != Some(""));
    let shared_options = service.shared_printer_options();
    let shared_printers = service.shared_printers();
    // A PostScript job skips the driver, so its Printer Options are neither checked nor sent.
    let checked = if spool_postscript || chosen.is_empty() || shared_options.is_some() {
        Default::default()
    } else {
        // The job goes to the printer the options were checked for, even if the default changes before it's sent.
        // A service that names no printers (the browser) has no options to check them against: it prints without them.
        let listed = if printer.is_none() { service.printers() } else { Vec::new() };
        let unnamed = printer.is_none() && listed.is_empty();
        printer = printer.or_else(|| marked_default(listed));
        match printer.as_deref() {
            Some(name) => checked_options(name, &service.printer_options(name), &chosen)?,
            None if unnamed => checked_options("", &[], &chosen)?,
            None => return Err("Choose a printer before applying driver options.".into()),
        }
    };
    // A RAW PostScript job skips the driver, so the kept Setup… settings and the job's Printer
    // Options do not reach the queue; say so rather than dropping them silently.
    let postscript_notice = service.kept_settings(printer.as_deref()) || !chosen.is_empty();
    if let Some(submit) = service.shared_print() {
        let pending_printer = printer.clone();
        let label = format!("Printing {title}");
        let failed = format!("{label} failed");
        let mut pending = crate::background::run(
            app,
            true,
            label,
            None,
            move |_| {
                let job = job.compose()?;
                let checked = if job.postscript { Default::default() } else { checked };
                let printer = job.printer.clone().or(printer);
                let mut warnings = job.warnings;
                if job.postscript && postscript_notice {
                    warnings.insert(0, POSTSCRIPT_DROPS_SETTINGS.into());
                }
                let (printer, checked) = match shared_options.filter(|_| !chosen.is_empty()) {
                    Some(list) => {
                        let name = printer
                            .or_else(|| shared_printers.and_then(|list| marked_default(list())))
                            .ok_or("Choose a printer before applying driver options.")?;
                        let checked = checked_options(&name, &list(&name), &chosen)?;
                        (Some(name), checked)
                    }
                    None => (printer, checked),
                };
                let note = submit(&PrintJob {
                    printer: printer.as_deref(),
                    title: &title,
                    pdf: if job.postscript { &[] } else { &job.data },
                    copies: job.copies,
                    collate: job.collate,
                    paper: paper.as_deref(),
                    postscript: job.postscript.then_some(job.data.as_slice()),
                    direct_pdf,
                    options: &checked.send,
                })?;
                let format = if job.postscript { "postscript" } else { "pdf" };
                let mut receipt = json!({"note": note, "warnings": warnings, "printer": printer, "format": format, "printed": true});
                record_options(&mut receipt, &checked);
                Ok(receipt)
            },
            move |app, result| {
                let mut receipt = result.inspect_err(|e| {
                    crate::background::show_print_failure(app, |app| show_failure(app, format!("{failed}: {e}")));
                })?;
                let mut warnings = warnings;
                for warning in io::notes_of(&receipt) {
                    if !warnings.contains(&warning) {
                        warnings.push(warning);
                    }
                }
                let note = receipt.as_object_mut().and_then(|fields| {
                    fields.remove("warnings");
                    fields.remove("note")
                });
                let ignored = receipt["ignoredPrinterOptions"].as_array().into_iter().flatten().filter_map(Value::as_str);
                show_printed(app, option_status(note.as_ref().and_then(Value::as_str).unwrap_or_default(), ignored), warnings);
                Ok(receipt)
            },
        )?;
        if pending.get("background").and_then(Value::as_bool) == Some(true) {
            // Acceptance by the worker is not acceptance by the spooler.
            pending["printer"] = json!(pending_printer);
            pending["printed"] = json!(false);
        }
        // Preserve the pages, byte count, format and warnings of a job composed here in automation replies.
        if let Some(fields) = pending.as_object() {
            for (key, value) in fields {
                v[key] = value.clone();
            }
        }
        return Ok(v);
    }
    let job = job.compose()?;
    let checked = if job.postscript { Default::default() } else { checked };
    let printer = job.printer.clone().or(printer);
    let mut warnings = warnings;
    for warning in job.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    if job.postscript && postscript_notice {
        warnings.insert(0, POSTSCRIPT_DROPS_SETTINGS.into());
    }
    let done = service.print(&PrintJob {
        printer: printer.as_deref(),
        title: &title,
        pdf: if job.postscript { &[] } else { &job.data },
        copies: job.copies,
        collate: job.collate,
        paper: paper.as_deref(),
        postscript: job.postscript.then_some(job.data.as_slice()),
        direct_pdf,
        options: &checked.send,
    })?;
    let asked = service.opens_dialog();
    record_options(&mut v, &checked);
    v["format"] = json!(if job.postscript { "postscript" } else { "pdf" });
    v["printer"] = json!(printer);
    v["printed"] = json!(!asked);
    if asked {
        v["dialogPending"] = json!(true);
        show_dialog_pending(app, done, &checked.ignored, warnings);
    } else {
        show_printed(app, option_status(&done, checked.ignored.iter().map(String::as_str)), warnings);
    }
    Ok(v)
}

/// The status line for a job handed to a print dialog: the service's `note`, then the driver options `ignored`, if any.
fn show_dialog_pending(app: &mut VectorcraftApp, note: String, ignored: &[String], mut warnings: Vec<String>) {
    if !ignored.is_empty() {
        warnings.insert(0, format!("These printer options are not sent to the print dialog: {}", ignored.join(", ")));
    }
    show_printed(app, note, warnings);
}

/// Show the jobs that failed after they were handed over ([`PrintService::take_failures`]).
pub(crate) fn drain_failures(app: &mut VectorcraftApp) {
    let failures = app.services.print.as_mut().map(|service| service.take_failures()).unwrap_or_default();
    if !failures.is_empty() {
        let message = failures.into_iter().map(|PrintFailure { title, error }| format!("Printing {title} failed: {error}")).collect::<Vec<_>>();
        crate::background::show_print_failure(app, |app| show_failure(app, message.join("; ")));
    }
}

fn record_options(receipt: &mut Value, checked: &CheckedOptions) {
    if !checked.send.is_empty() {
        receipt["printerOptions"] = Value::Object(checked.send.iter().map(|(key, choice)| (key.clone(), json!(choice))).collect());
    }
    if !checked.ignored.is_empty() {
        receipt["ignoredPrinterOptions"] = json!(checked.ignored);
    }
}

/// The status line for a sent job: its `note`, or the driver options the printer doesn't offer, which it printed without.
fn option_status<'a>(note: &str, ignored: impl Iterator<Item = &'a str>) -> String {
    let names = ignored.collect::<Vec<_>>().join(", ");
    if names.is_empty() { note.to_string() } else { format!("Printed without the printer options it doesn't offer: {names}") }
}

pub(crate) fn show_printed(app: &mut VectorcraftApp, mut status: String, mut warnings: Vec<String>) {
    let Some(first) = warnings.first() else {
        app.status(status);
        return;
    };
    let receipt = warnings.iter().any(|warning| warning == STROKE_OUTLINE_LOBES).then(|| status.clone());
    let mut parts = vec![status.clone(), first.clone()];
    status.push_str(" — ");
    status.push_str(first);
    if let Some(receipt) = receipt {
        if first != STROKE_OUTLINE_LOBES {
            status.push_str(" — ");
            status.push_str(STROKE_OUTLINE_LOBES);
            parts.push(STROKE_OUTLINE_LOBES.into());
        }
        warnings.insert(0, receipt);
    }
    let tracked = std::mem::take(&mut app.ui.script_print_failure_notes)
        .into_iter()
        .filter_map(|(failure, index)| {
            let note = app.ui.status_notes.as_ref()?.1.get(index)?.clone();
            let index = warnings.len();
            warnings.push(note);
            Some((failure, index))
        })
        .collect();
    io::show_with_notes(app, status, warnings);
    app.ui.status_print_parts = Some((app.ui.status.clone(), parts));
    app.ui.script_print_failure_notes = tracked;
}

#[cfg(test)]
#[test]
fn print_receipt_shows_the_final_outline_warning() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let receipt = "Sent to Office Laser";
    let other = "Art is larger than the imageable area";
    show_printed(&mut app, receipt.into(), vec![]);
    assert_eq!(app.ui.status, receipt);
    assert!(app.ui.status_notes.is_none());

    show_printed(&mut app, receipt.into(), vec![other.into(), STROKE_OUTLINE_LOBES.into()]);
    assert!(app.ui.status.starts_with(receipt));
    assert!(app.ui.status.contains(STROKE_OUTLINE_LOBES));
    let (_, notes) = app.ui.status_notes.unwrap();
    assert_eq!(notes, [receipt, other, STROKE_OUTLINE_LOBES]);
}

/// Shows `failure` in the status bar and keeps the current hover notes or previously tracked script failures.
fn show_failure(app: &mut VectorcraftApp, failure: String) {
    let mut tracked = std::mem::take(&mut app.ui.script_print_failure_notes);
    let mut notes =
        app.ui.status_notes.take().filter(|(status, _)| *status == app.ui.status || !tracked.is_empty()).map(|(_, notes)| notes).unwrap_or_default();
    if notes.is_empty() {
        app.status(failure);
        return;
    }
    notes.insert(0, failure.clone());
    app.ui.insert_note_slot(0);
    for (_, index) in &mut tracked {
        *index += 1;
    }
    show_with_kept_notes(app, failure, notes);
    app.ui.script_print_failure_notes = tracked;
}

fn show_with_kept_notes(app: &mut VectorcraftApp, status: String, notes: Vec<String>) {
    let startup_text = std::mem::take(&mut app.ui.status_startup_note_text);
    io::show_with_notes(app, status, notes);
    app.ui.status_startup_note_text = startup_text;
}

#[cfg(test)]
mod ppd_watch_tests {
    use super::*;

    #[test]
    fn print_warnings_keep_pending_script_failures() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let failure = format!("{SCRIPT_PRINT_FAILED}: printer busy");
        io::show_with_notes(&mut app, failure.clone(), vec![failure.clone()]);
        app.ui.script_print_failure_notes.push((4, 0));
        let warning = "One linked image printed from its preview".to_string();
        show_printed(&mut app, "Printed".into(), vec![warning.clone()]);
        assert_eq!(app.ui.status_notes.unwrap().1, vec![warning, failure]);
        assert_eq!(app.ui.script_print_failure_notes, vec![(4, 1)]);
    }

    #[test]
    fn ppd_retries_only_after_the_interval() {
        let origin = PpdInstant::now();
        assert!(!ppd_retry_due(None, origin));
        assert!(!ppd_retry_due(Some(origin), origin));
        assert!(!ppd_retry_due(Some(origin), origin + PPD_RETRY / 2));
        assert!(ppd_retry_due(Some(origin), origin + PPD_RETRY));
        assert!(!ppd_retry_due(Some(origin + PPD_RETRY), origin));
    }

    #[test]
    fn ppd_watch_reuses_unchanged_files_and_checks_preserved_metadata() {
        let dir = vectorcraft_testkit::TempDir::new("vc-watch-ppd");
        let path = dir.join("fixture.ppd");
        let path = path.to_str().unwrap();
        let mut watch = PpdWatch::default();
        assert!(watch.stamp("").is_none());
        assert!(watch.stamp(path).is_none());
        std::fs::write(path, b"first").unwrap();
        let denied = vectorcraft_engine::file_access::AutomationRoots::none();
        vectorcraft_engine::file_access::confine(Some(&denied), || {
            assert!(watch.stamp(path).is_none());
            assert!(ppd_digest(path).is_none());
        });
        let first = watch.stamp(path).unwrap();
        let checked = watch.checked.unwrap();
        let held = checked + std::time::Duration::from_secs(86_400);
        watch.checked = Some(held);
        assert_eq!(watch.stamp(path), Some(first.clone()));
        assert_eq!(watch.checked, Some(held), "no content read before the controlled deadline");
        let expired = checked - PPD_RETRY;
        watch.checked = Some(expired);
        assert_eq!(watch.stamp(path), Some(first.clone()), "unchanged content keeps the cache key");
        assert_ne!(watch.checked, Some(expired));
        std::fs::write(path, b"other").unwrap();
        watch.checked = Some(expired);
        let changed = watch.stamp(path).unwrap();
        assert_ne!(changed, first);
        assert_ne!(changed.digest, first.digest, "content checks detect equal-length edits");
        // Simulate a platform whose metadata remains unchanged after the edit.
        watch.stamp.as_mut().unwrap().digest = first.digest;
        watch.checked = Some(expired);
        assert_eq!(watch.stamp(path), Some(changed));
        std::fs::remove_file(path).unwrap();
        assert!(watch.stamp(path).is_none());
        assert!(ppd_digest(path).is_none());
        assert!(watch.stamp(std::env::temp_dir().to_str().unwrap()).is_none());
        assert!(ppd_digest(std::env::temp_dir().to_str().unwrap()).is_none());
        std::fs::write(path, b"other").unwrap();
        assert!(watch.stamp(path).is_some(), "restoration refreshes without waiting");
        std::fs::remove_file(path).unwrap();
    }
}
