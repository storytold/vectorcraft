//! Printing through the platform. The host app installs a [`PrintService`] ([`crate::Services`]):
//! the desktop hands the job to the system's print spooler, the web to the browser's print dialog.
//! `file.print` with settings sends the engine's print-ready PDF (`file.print` in the engine) to
//! it, or saves the PDF when asked to (`toFile`, `path`) or when there is no print service; a
//! PostScript file (`format: "postscript"`, or a `.ps` path) is always saved. `print.printers`
//! lists the printers, `print.printerOptions` a printer's driver options (the paper tray, the
//! media type…), which the print settings keep (`printerOptions`) and the job carries.
//!
//! A script run started in the app gets the printers of a service that lets scripts print
//! ([`PrintService::scripts_may_print`], the desktop's), as names only. The jobs a script prepares
//! for them are sent after the run's changes are kept and the person approves them
//! ([`crate::dialogs::script_run::PRINT_KIND`], [`send_script_prints`]).

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::script::printing::{PreparedPrint, Printers};
use vectorcraft_pdf::Media;

use crate::{VectorcraftApp, io};

pub use craft::print::PrinterOption;
pub use craft::print::ui::Printer;

/// A print job: a print-ready PDF, every copy and page in it.
pub struct PrintJob<'a> {
    /// The printer; `None` = the system's default (the web: the browser's print dialog).
    pub printer: Option<&'a str>,
    /// The job's name in the print queue.
    pub title: &'a str,
    pub pdf: &'a [u8],
    /// The printer driver's keyword for the paper the job prints on (`Letter`, `CR80`, `iso_a4_210x297mm`), sent to
    /// CUPS as the job's `media`; `None` leaves the paper to the queue.
    pub paper: Option<&'a str>,
    /// Send the PDF to the printer's own PDF interpreter over its RAW TCP port instead of
    /// spooling it through the platform driver (Windows).
    pub direct_pdf: bool,
    /// The printer driver's job options (keyword, choice), such as `InputSlot` → `Tray2`: only
    /// options the printer offers, each with one of its choices ([`checked_options`]).
    pub options: &'a [(String, String)],
}

/// Submission callable from the desktop background worker.
pub type SharedPrintFn = std::sync::Arc<dyn Fn(&PrintJob<'_>) -> Result<String, String> + Send + Sync>;

/// Printer discovery callable from a background job.
pub type SharedPrintersFn = std::sync::Arc<dyn Fn() -> Vec<Printer> + Send + Sync>;

/// Driver-option discovery callable from a background job.
pub type SharedPrinterOptionsFn = std::sync::Arc<dyn Fn(&str) -> Vec<PrinterOption> + Send + Sync>;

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
pub type Papers = PrinterLookup<Vec<Paper>>;

/// The result of reading the driver's catalog without waiting on the UI thread.
pub enum PrinterLookup<T> {
    /// The lookup finished.
    Ready(T),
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
const PAPER_SIDE: std::ops::RangeInclusive<f64> = 72.0..=14400.0;

/// `paper`, unless the list is full, its key is taken or a side is outside 72–14400 pt.
fn push_paper(papers: &mut Vec<Paper>, paper: Paper) {
    let fits = PAPER_SIDE.contains(&paper.width) && PAPER_SIDE.contains(&paper.height);
    if fits && papers.len() < MAX_PAPERS && papers.iter().all(|p| p.key != paper.key) {
        papers.push(Paper { label: paper.label.chars().take(MAX_PAPER_LABEL).collect(), ..paper });
    }
}

/// The paper sizes of a PPD: each `*PaperDimension` entry (`*PaperDimension CR80/CR80 Card: "153 243"`), named by
/// its own label or else by the `*PageSize` entry with the same keyword. Sizes outside 72–14400 pt, repeated keywords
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
    let for_printer = !service.turns_landscape();
    Some(Printers::new(service.printers().into_iter().map(|p| (p.name, p.default)), for_printer))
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
                            Vec::new()
                        });
                    if failures.len() >= 64 {
                        let (_, index) = failures.remove(0);
                        if kept.get(index).is_some_and(|n| n.starts_with(SCRIPT_PRINT_FAILED)) {
                            kept.remove(index);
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
                    failures.push((app.ui.script_print_failures, 0));
                    io::show_with_notes(app, failure, kept);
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
                                    }
                                    kept.insert(0, note.clone());
                                    app.ui.script_print_receipt = Some(note);
                                }
                                if let Some(first) = kept.first().cloned() {
                                    io::show_with_notes(app, first, kept);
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
                    for (_, i) in &mut failures {
                        if *i > index {
                            *i -= 1;
                        }
                    }
                }
                if let Some(failure) = kept.iter().find(|n| n.starts_with(SCRIPT_PRINT_FAILED)).cloned() {
                    io::show_with_notes(app, failure, kept);
                } else {
                    let note = notes["notes"].as_array().and_then(|n| n.last()).and_then(Value::as_str).unwrap_or_default().to_string();
                    if !note.is_empty() && !kept.is_empty() {
                        if kept.first() == app.ui.script_print_receipt.as_ref() {
                            kept.remove(0);
                        }
                        if !kept.is_empty() {
                            kept.insert(0, note.clone());
                            app.ui.script_print_receipt = Some(note.clone());
                        }
                    }
                    match kept.first().cloned() {
                        Some(first) => io::show_with_notes(app, first, kept),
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
        match submit(&PrintJob { printer: Some(&job.printer), title: &job.title, pdf: &job.pdf, paper: None, direct_pdf: false, options: &[] }) {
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
/// `path` or no print service. A PostScript file
/// (`format: "postscript"` or a `.ps` path, at `level`, flattened with `flattenerPreset`) is saved
/// the same way.
pub fn run(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let postscript = s("format").as_deref() == Some("postscript") || s("path").is_some_and(|path| fileio::extension(&path) == "ps");
    let to_file = p.get("toFile").and_then(Value::as_bool).unwrap_or(false) || s("path").is_some() || postscript;
    let paper = paper_param(p)?;
    let direct_pdf = p.get("directPdf").and_then(Value::as_bool).unwrap_or(false);
    if paper.is_some() && (to_file || direct_pdf || !app.services.print.as_ref().is_some_and(|s| s.applies_paper())) {
        return Err("The print service cannot apply a paper keyword for this job.".into());
    }
    let mut q = json!({});
    for k in ["preset", "settings", "format", "level", "flattenerPreset", "maxPages"] {
        // An explicit null `maxPages` goes on, so the engine rejects it instead of printing every page.
        if let Some(v) = p.get(k).filter(|v| !v.is_null() || k == "maxPages") {
            q[k] = v.clone();
        }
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
        if let Some(path) = s("path") {
            q["path"] = json!(path);
        }
        return io::run_to_file(app, "file.print", if postscript { "ps" } else { "pdf" }, q, move |app, path, mut v| {
            io::report_saved(app, &path, &v);
            if !to_file {
                app.ui.status.push_str(" (printing isn't available here: the job was saved as a PDF)");
            }
            v["path"] = json!(path);
            v["printed"] = json!(false);
            Ok(v)
        });
    }
    if app.services.print.as_ref().is_some_and(|s| !s.turns_landscape()) {
        q["forPrinter"] = json!(true);
    }
    let mut v = app.session.execute("file.print", &q).map_err(|e| e.to_string())?;
    // A job past `maxPages` is not composed: the reply is `{pages, format}` and nothing is sent.
    if q.get("maxPages").is_some() && v.get("dataBase64").is_none() {
        return Ok(v);
    }
    let data = v.as_object_mut().and_then(|o| o.remove("dataBase64"));
    let pdf = data.as_ref().and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or("the print job has no data")?;
    let title = app.session.active().map(|d| d.title()).unwrap_or_default();
    let mut printer = s("printer").filter(|n| !n.is_empty());
    let service = app.services.print.as_mut().ok_or("no print service")?;
    // The driver options go to the queue as the printer offers them.
    let mut chosen = v.as_object_mut().and_then(|o| o.remove("printerOptions")).and_then(|o| o.as_object().cloned()).unwrap_or_default();
    chosen.retain(|_, value| value.as_str() != Some(""));
    let shared_options = service.shared_printer_options();
    let shared_printers = service.shared_printers();
    let checked = if chosen.is_empty() || shared_options.is_some() {
        Default::default()
    } else {
        // The job goes to the printer the options were checked for, even if the default changes before it's sent.
        printer = printer.or_else(|| default_printer(service.as_mut()));
        let name = printer.as_deref().ok_or("Choose a printer before applying driver options.")?;
        checked_options(name, &service.printer_options(name), &chosen)?
    };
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
                    pdf: &pdf,
                    paper: paper.as_deref(),
                    direct_pdf,
                    options: &checked.send,
                })?;
                let mut receipt = json!({"note": note, "printer": printer, "printed": true});
                record_options(&mut receipt, &checked);
                Ok(receipt)
            },
            move |app, result| {
                let mut receipt = result.inspect_err(|e| {
                    crate::background::show_print_failure(app, |app| show_failure(app, format!("{failed}: {e}")));
                })?;
                let note = receipt.as_object_mut().and_then(|fields| fields.remove("note"));
                let ignored = receipt["ignoredPrinterOptions"].as_array().into_iter().flatten().filter_map(Value::as_str);
                show_option_receipt(app, note.as_ref().and_then(Value::as_str).unwrap_or_default(), ignored);
                Ok(receipt)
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
    let done = service.print(&PrintJob {
        printer: printer.as_deref(),
        title: &title,
        pdf: &pdf,
        paper: paper.as_deref(),
        direct_pdf,
        options: &checked.send,
    })?;
    show_option_receipt(app, &done, checked.ignored.iter().map(String::as_str));
    record_options(&mut v, &checked);
    v["printer"] = json!(printer);
    v["printed"] = json!(true);
    Ok(v)
}

fn record_options(receipt: &mut Value, checked: &CheckedOptions) {
    if !checked.send.is_empty() {
        receipt["printerOptions"] = Value::Object(checked.send.iter().map(|(key, choice)| (key.clone(), json!(choice))).collect());
    }
    if !checked.ignored.is_empty() {
        receipt["ignoredPrinterOptions"] = json!(checked.ignored);
    }
}

fn show_option_receipt<'a>(app: &mut VectorcraftApp, note: &str, ignored: impl Iterator<Item = &'a str>) {
    let names = ignored.collect::<Vec<_>>().join(", ");
    if names.is_empty() {
        app.status(note);
    } else {
        app.status(format!("Printed without the printer options it doesn't offer: {names}"));
    }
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
    for (_, index) in &mut tracked {
        *index += 1;
    }
    io::show_with_notes(app, failure, notes);
    app.ui.script_print_failure_notes = tracked;
}
