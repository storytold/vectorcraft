//! Printing through the platform. The host app installs a [`PrintService`] ([`crate::Services`]):
//! the desktop hands the job to the system's print spooler, the web to the browser's print dialog.
//! `file.print` with settings sends the engine's print-ready data to it: PostScript for a printer
//! whose driver is a PostScript driver ([`PrintService::uses_postscript`], which the desktop reads
//! from the driver so a print-and-cut queue keeps `CutContour` and other named inks), a PDF to every
//! other printer, or saves the PDF when asked to (`toFile`, `path`) or when there is no print
//! service; a PostScript file (`format: "postscript"`, or a `.ps` path) is always saved.
//! `print.printers` lists the printers.
//!
//! A script run started in the app gets the printers of a service that lets scripts print
//! ([`PrintService::scripts_may_print`], the desktop's), as names only. The jobs a script prepares
//! for them are sent after the run's changes are kept and the person approves them
//! ([`crate::dialogs::script_run::PRINT_KIND`], [`send_script_prints`]).

use serde_json::{Value, json};
use vectorcraft_engine::cmd::print::{PreviewArtwork, to_postscript};
use vectorcraft_engine::script::printing::{PreparedPrint, Printers};
use vectorcraft_pdf::Media;
use vectorcraft_render::effects::stroke::STROKE_OUTLINE_LOBES;

use crate::{VectorcraftApp, io};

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
}

/// Submission callable from the desktop background worker.
pub type SharedPrintFn = std::sync::Arc<dyn Fn(&PrintJob<'_>) -> Result<String, String> + Send + Sync>;

/// Printer discovery callable from a background job.
pub type SharedPrintersFn = std::sync::Arc<dyn Fn() -> Vec<Printer> + Send + Sync>;

/// The queue and whether it takes PostScript, decided on a background job: `(resolved printer,
/// verdict)`. `None` for the verdict means the driver could not be read.
pub type SharedPostscriptFn = std::sync::Arc<dyn Fn(Option<&str>) -> (Option<String>, Option<bool>) + Send + Sync>;

/// The platform's printing ([`crate::Services::print`]).
pub trait PrintService {
    /// The printers the system knows (none: only the default one, or the browser's dialog).
    fn printers(&mut self) -> Vec<Printer>;
    /// Send `job` to its printer → what happened, for the status bar.
    fn print(&mut self, job: &PrintJob) -> Result<String, String>;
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
    /// Whether the print queue makes a job's copies ([`PrintJob::copies`]). Without it, every copy
    /// is in the PDF.
    fn makes_copies(&self) -> bool {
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
    /// Setup…: open the system's settings of `printer` (`None`: the printers).
    fn setup(&mut self, _printer: Option<&str>) -> Result<(), String> {
        Err("there are no printer settings to open here".into())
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
pub enum Papers {
    /// The lookup finished; an empty list uses the dialog's sizes.
    Ready(Vec<Paper>),
    /// Poll again on a later frame.
    Pending,
}

/// A paper size a printer's driver offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Paper {
    /// The driver's keyword for it (`Letter`, `CR80`), or its form name on Windows (the number when unnamed).
    pub key: String,
    /// What the driver calls it (`US Letter`); the keyword when it gives no name.
    pub label: String,
    /// Width in points.
    pub width: f64,
    /// Height in points.
    pub height: f64,
}

/// Most sizes kept from one driver; a PPD is a text file from the printer vendor.
const MAX_PAPERS: usize = 400;
/// Longest paper label kept, in characters.
const MAX_PAPER_LABEL: usize = 128;
/// The smallest and largest paper side the print settings take (`media: custom`), in points.
const PAPER_SIDE: std::ops::RangeInclusive<f64> = vectorcraft_pdf::MIN_PAPER_SIDE..=vectorcraft_pdf::MAX_PAPER_SIDE;

/// `paper`, unless the list is full, its key is taken or a side is outside 3–14400 pt.
fn push_paper(papers: &mut Vec<Paper>, paper: Paper) {
    let fits = PAPER_SIDE.contains(&paper.width) && PAPER_SIDE.contains(&paper.height);
    if fits && papers.len() < MAX_PAPERS && papers.iter().all(|p| p.key != paper.key) {
        papers.push(Paper { label: paper.label.chars().take(MAX_PAPER_LABEL).collect(), ..paper });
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
            push_paper(&mut papers, Paper { key: name.into(), label: label.into(), width, height });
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

/// The paper sizes in tab-separated lines of number, name, width and height (hundredths of an inch), as Windows'
/// printer settings list them (`PrinterSettings.PaperSizes`). The same limits as [`ppd_papers`] apply. A name
/// listed again with another size stays in the list, keyed by its name and size, and every size of that name
/// shows its size in inches after the name; one listed again with the same size is left out.
pub fn windows_papers(out: &str) -> Vec<Paper> {
    let mut papers: Vec<Paper> = Vec::new();
    for line in out.lines() {
        let fields: Vec<&str> = line.trim_end_matches('\r').split('\t').map(str::trim).collect();
        let [key, label, w, h] = fields[..] else { continue };
        let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>()) else { continue };
        if !key.is_empty() {
            let label = if label.is_empty() { key } else { label };
            let (width, height) = (w * 0.72, h * 0.72);
            let key = format!("{label}\t{w}x{h}");
            push_paper(&mut papers, Paper { key, label: label.into(), width, height });
        }
    }
    // Sizes that share a name show their size in inches after it.
    // A shown name that is still another paper's gets a number after it.
    let names: Vec<String> = papers.iter().map(|p| p.key.split('\t').next().unwrap_or_default().to_string()).collect();
    let inches = |pt: f64| (pt / 0.72).round() / 100.0;
    for i in 0..papers.len() {
        if names.iter().filter(|n| **n == names[i]).count() < 2 {
            papers[i].key = names[i].clone();
            continue;
        }
        let p = &papers[i];
        let suffix = format!(" ({} x {} {})", inches(p.width), inches(p.height), tl!("in"));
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
                push_paper(&mut papers, Paper { key: choice.into(), label: choice.into(), width, height });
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
                push_paper(&mut papers, Paper { key: name.into(), label: name.into(), width, height });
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

/// The printers a script run may print to: the print service's, by name, when it lets scripts
/// print; `None` otherwise.
pub fn script_printers(app: &mut VectorcraftApp) -> Option<Printers> {
    let service = app.services.print.as_mut().filter(|s| s.scripts_may_print())?;
    let (for_printer, spooler_copies) = (!service.turns_landscape(), service.makes_copies());
    Some(Printers::new(service.printers().into_iter().map(|p| (p.name, p.default)), for_printer).with_spooler_copies(spooler_copies))
}

/// Runs the engine command `id`. A `script.run`, or a `script.startup.run` whose reason is not
/// `launch`, started here lists the printers its first run may print to ([`script_printers`]), and
/// only that run lists them; the runs `script.startup.run` queues list the same printers as they
/// start ([`crate::script_runs::poll`]). The startup scripts run at launch list no printers, so the
/// first window does not wait on the print service.
pub(crate) fn execute_listing_printers(app: &mut VectorcraftApp, id: &str, params: &Value) -> Result<Value, String> {
    let lists = id == "script.run" || (id == "script.startup.run" && params.get("reason").and_then(Value::as_str) != Some("launch"));
    let listed = if lists { script_printers(app) } else { None };
    app.session.script_printers = listed.clone();
    let r = app.session.execute(id, params).map_err(|e| e.to_string());
    app.session.script_printers = None;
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

/// `file.print` with settings: print the active document with `settings` (over the document's, or
/// over those of the print preset `preset` names) on `printer` (default: the system's default), or
/// save the job as a PDF at `path` (else a picked file, the web downloads it) with `toFile`, a
/// `path` or no print service. A PostScript printer (a PostScript driver, as a cut queue has) gets
/// the job as PostScript, so named inks such as `CutContour` reach its RIP. PostScript is saved the
/// same way, with `level`, `dataFormat`, and `flattenerPreset`. An explicit `format` takes
/// precedence over the path suffix.
pub fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    run_with_preview(app, p, None)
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
    let mut q = json!({});
    for k in ["preset", "settings", "format", "level", "dataFormat", "flattenerPreset", "maxPages"] {
        // An explicit null `maxPages` goes on, so the engine rejects it instead of printing every page.
        if let Some(v) = p.get(k).filter(|v| !v.is_null() || k == "maxPages") {
            q[k] = v.clone();
        }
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
            path.map(str::to_owned),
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
    let mut printer = s("printer").filter(|n| !n.is_empty());
    // A PostScript driver gets PostScript, as a PostScript RIP expects: it reads the named inks
    // (CutContour and the like) from the PostScript colour resources, not from process pixels.
    // Only an unspecified format is chosen here; an explicit one (PDF or a bad value the engine
    // refuses) keeps its existing meaning.
    let format_given = p.get("format").is_some_and(|v| !v.is_null());
    // `Some`: an answer (an explicit format, no print service, or a verdict already cached).
    // `None`: the queue's driver is not known yet; the background job decides from two composed
    // payloads, so the UI thread never waits for a spooler call.
    let mut decide_on_worker: Option<SharedPostscriptFn> = None;
    let capability = if direct_pdf || format_given {
        Some(false)
    } else if let Some(service) = app.services.print.as_mut() {
        match service.cached_postscript(printer.as_deref()) {
            Some(verdict) => verdict,
            None => {
                decide_on_worker = service.shared_postscript();
                if decide_on_worker.is_some() {
                    None
                } else {
                    // No worker-only answer (the web, or a service without one): ask here.
                    if let Some(name) = service.resolve_printer(printer.as_deref()) {
                        printer = Some(name);
                    }
                    service.uses_postscript(printer.as_deref())
                }
            }
        }
    } else {
        Some(false)
    };
    let cold = decide_on_worker.is_some() && capability.is_none();
    let spool_postscript = capability.unwrap_or(false);
    if spool_postscript {
        q["format"] = json!("postscript");
    }
    if app.services.print.as_ref().is_some_and(|s| !s.turns_landscape()) {
        q["forPrinter"] = json!(true);
    }
    // A printer's own PDF interpreter gets every copy in the PDF: nothing else asks it for them.
    if !direct_pdf && !cold && app.services.print.as_ref().is_some_and(|s| s.makes_copies()) {
        q["spoolerCopies"] = json!(true);
    }
    let compose = |app: &mut VectorcraftApp, params: &Value| -> Result<Value, String> {
        match preview {
            Some(preview) => app.session.execute_print_preview(params, preview),
            None => app.session.execute("file.print", params),
        }
        .map_err(|e| e.to_string())
    };
    let mut v = compose(app, &q)?;
    // A job past `maxPages` is not composed: the reply is `{pages, format}` and nothing is sent.
    if q.get("maxPages").is_some() && v.get("dataBase64").is_none() {
        return Ok(v);
    }
    let data = v.as_object_mut().and_then(|o| o.remove("dataBase64"));
    let data = data.as_ref().and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or("the print job has no data")?;
    let copies = v.get("copies").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let collate = v.get("collate").and_then(Value::as_bool).unwrap_or(true);
    let title = app.session.active().map(|d| d.title()).unwrap_or_default();
    let warnings = io::notes_of(&v);
    // A queue with no verdict is composed as a PDF above and as PostScript here: the job sends
    // whichever its driver reads, so the choice costs the UI thread no spooler time.
    let (postscript_data, postscript_warnings) = if cold {
        let mut ps = q.clone();
        ps["format"] = json!("postscript");
        if let Some(params) = ps.as_object_mut() {
            params.remove("spoolerCopies");
        }
        let mut v_ps = compose(app, &ps)?;
        let bytes = v_ps.as_object_mut().and_then(|o| o.remove("dataBase64"));
        let bytes =
            bytes.as_ref().and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or("the PostScript print job has no data")?;
        (Some(bytes), io::notes_of(&v_ps))
    } else {
        (None, Vec::new())
    };
    let service = app.services.print.as_mut().ok_or("no print service")?;
    if let Some(submit) = service.shared_print() {
        let pending_printer = printer.clone();
        let label = format!("Printing {title}");
        let failed = format!("{label} failed");
        let decide = decide_on_worker.clone();
        let mut pending = crate::background::run(
            app,
            true,
            label,
            None,
            move |_| {
                let (name, verdict) = if cold {
                    decide.as_ref().map(|decide| decide(printer.as_deref())).unwrap_or((printer.clone(), capability))
                } else {
                    (printer.clone(), capability)
                };
                let verdict = verdict.ok_or_else(|| {
                    format!(
                        "the print driver of {} could not be read, so the job was not sent: try printing again",
                        name.as_deref().unwrap_or("the default printer")
                    )
                })?;
                let (pdf, postscript, format, notes) = if verdict {
                    // Cold: the PostScript copy composed beside the PDF is the job. Warm: the one
                    // composition was already PostScript, and its notes are the job's notes.
                    let postscript = postscript_data.as_deref().unwrap_or(data.as_slice());
                    let notes = if cold { postscript_warnings.clone() } else { warnings.clone() };
                    (&[][..], Some(postscript), "postscript", notes)
                } else {
                    (data.as_slice(), None, "pdf", warnings.clone())
                };
                let job = PrintJob { printer: name.as_deref(), title: &title, pdf, copies, collate, paper: paper.as_deref(), postscript, direct_pdf };
                submit(&job).map(|note| json!({ "note": note, "printer": name, "format": format, "warnings": notes }))
            },
            move |app, result| {
                let receipt = result.inspect_err(|e| {
                    crate::background::show_print_failure(app, |app| show_failure(app, format!("{failed}: {e}")));
                })?;
                let notes = receipt["warnings"]
                    .as_array()
                    .map(|notes| notes.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default();
                show_printed(app, receipt["note"].as_str().unwrap_or_default().to_string(), notes);
                Ok(json!({ "printer": receipt["printer"], "printed": true, "format": receipt["format"] }))
            },
        )?;
        if pending.get("background").and_then(Value::as_bool) == Some(true) {
            // Acceptance by the worker is not acceptance by the spooler.
            pending["printer"] = json!(pending_printer);
            pending["printed"] = json!(false);
        }
        // Preserve the engine's pages, byte count, format and warnings in automation replies.
        if let Some(fields) = pending.as_object() {
            for (key, value) in fields {
                v[key] = value.clone();
            }
        }
        return Ok(v);
    }
    let (name, verdict) = if cold {
        decide_on_worker.as_ref().map(|decide| decide(printer.as_deref())).unwrap_or((printer.clone(), capability))
    } else {
        (printer.clone(), capability)
    };
    let verdict = verdict.ok_or_else(|| {
        format!(
            "the print driver of {} could not be read, so the job was not sent: try printing again",
            name.as_deref().unwrap_or("the default printer")
        )
    })?;
    let (pdf, postscript, format, notes) = if verdict {
        let postscript = postscript_data.as_deref().unwrap_or(data.as_slice());
        let notes = if cold { postscript_warnings } else { warnings };
        (&[][..], Some(postscript), "postscript", notes)
    } else {
        (data.as_slice(), None, "pdf", warnings)
    };
    let job = PrintJob { printer: name.as_deref(), title: &title, pdf, copies, collate, paper: paper.as_deref(), postscript, direct_pdf };
    let done = service.print(&job)?;
    show_printed(app, done, notes);
    v["printer"] = json!(name);
    v["format"] = json!(format);
    v["printed"] = json!(true);
    Ok(v)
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
