//! Printing through the platform. The host app installs a [`PrintService`] ([`crate::Services`]):
//! the desktop hands the job to the system's print spooler, the web to the browser's print dialog.
//! `file.print` with settings sends the engine's print-ready PDF (`file.print` in the engine) to
//! it, or saves the PDF when asked to (`toFile`, `path`) or when there is no print service; a
//! PostScript file (`format: "postscript"`, or a `.ps` path) is always saved. `print.printers`
//! lists the printers.
//!
//! A script run started in the app gets the printers of a service that lets scripts print
//! ([`PrintService::scripts_may_print`], the desktop's), as names only. The jobs a script prepares
//! for them are sent after the run's changes are kept and the person approves them
//! ([`crate::dialogs::script_run::PRINT_KIND`], [`send_script_prints`]).

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::script::printing::{PreparedPrint, Printers};

use crate::{VectorcraftApp, io};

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
}

/// Submission callable from the desktop background worker.
pub type SharedPrintFn = std::sync::Arc<dyn Fn(&PrintJob<'_>) -> Result<String, String> + Send + Sync>;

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
    /// Whether the system turns a landscape page to fit the paper. macOS's print queues put
    /// each page on the paper as it is, so their jobs are written upright (`file.print`'s
    /// `forPrinter`); Windows and the browser's print dialog turn them themselves.
    fn turns_landscape(&self) -> bool {
        true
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
        Papers::Ready(PaperCatalog::default())
    }
}

/// A driver's paper sizes, or a lookup still running on a worker.
pub enum Papers {
    /// The lookup finished; an empty list uses the dialog's sizes.
    Ready(PaperCatalog),
    /// Poll again on a later frame.
    Pending,
}

/// The fixed sizes and optional custom media supported by one queue.
#[derive(Default)]
pub struct PaperCatalog {
    /// Driver forms within the limits of the paper editor.
    pub sizes: Vec<Paper>,
    #[cfg(unix)]
    cups: craft::print::cups::MediaCatalog,
}

impl From<Vec<Paper>> for PaperCatalog {
    fn from(sizes: Vec<Paper>) -> Self {
        Self { sizes, ..Self::default() }
    }
}

impl PaperCatalog {
    /// Apply the editor's size limits while retaining the driver's separate custom media ranges.
    #[cfg(unix)]
    pub fn from_cups(mut catalog: craft::print::cups::MediaCatalog) -> Self {
        let sizes = std::mem::take(&mut catalog.sizes);
        let sizes = cups_driver_papers(sizes.into_iter().map(|size| (size.key, size.label, size.width, size.height)));
        Self { sizes, cups: catalog }
    }

    pub(crate) fn offers_custom_media(&self) -> bool {
        #[cfg(unix)]
        {
            self.cups.custom_ranges.iter().any(|range| {
                range.min_width <= *PAPER_SIDE.end()
                    && range.max_width >= *PAPER_SIDE.start()
                    && range.min_height <= *PAPER_SIDE.end()
                    && range.max_height >= *PAPER_SIDE.start()
            })
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    pub(crate) fn custom_media(&self, width: f64, height: f64) -> Option<String> {
        if !PAPER_SIDE.contains(&width) || !PAPER_SIDE.contains(&height) {
            return None;
        }
        #[cfg(unix)]
        {
            self.cups.custom_media(width, height)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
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

/// Keep CUPS queue keywords and labels, while applying the limits of VectorCraft's paper editor.
pub fn cups_driver_papers(forms: impl IntoIterator<Item = (String, String, f64, f64)>) -> Vec<Paper> {
    let mut papers = Vec::new();
    for (key, label, width, height) in forms {
        push_paper(&mut papers, Paper { key, label, width, height });
    }
    papers
}

/// The paper sizes in tab-separated lines of number, name, width and height (hundredths of an inch), as Windows'
/// printer settings list them (`PrinterSettings.PaperSizes`). The same limits as [`cups_driver_papers`] apply. A name
/// listed again with another size stays in the list, keyed by its name and size, and every size of that name
/// shows its size in inches after the name; one listed again with the same size is left out.
pub fn windows_papers(out: &str) -> Vec<Paper> {
    let forms = out.lines().filter_map(|line| {
        let fields: Vec<&str> = line.trim_end_matches('\r').split('\t').map(str::trim).collect();
        let [kind, label, width, height] = fields[..] else { return None };
        let width = width.parse::<f64>().ok()? * 0.72;
        let height = height.parse::<f64>().ok()? * 0.72;
        let label = if label.is_empty() { kind } else { label };
        (!kind.is_empty()).then(|| (label.to_owned(), width, height))
    });
    windows_driver_papers(forms)
}

/// Convert named driver forms in points into the choices shown by the Windows print dialog.
pub fn windows_driver_papers(forms: impl IntoIterator<Item = (String, f64, f64)>) -> Vec<Paper> {
    let mut papers = Vec::new();
    for (label, width, height) in forms {
        let key = format!("{label}\t{width}x{height}");
        push_paper(&mut papers, Paper { key, label, width, height });
    }
    // Sizes that share a name show their size in inches after it.
    // A shown name that is still another paper's gets a number after it.
    let names: Vec<String> = papers.iter().map(|p| p.key.rsplit_once('\t').map_or(p.label.as_str(), |(name, _)| name).to_owned()).collect();
    // Older presets identify same-name forms by dimensions in hundredths of an inch.
    let legacy_keys: Vec<String> =
        papers.iter().zip(&names).map(|(p, name)| format!("{name}\t{}x{}", (p.width / 0.72).round(), (p.height / 0.72).round())).collect();
    let inches = |pt: f64| (pt / 0.72).round() / 100.0;
    for i in 0..papers.len() {
        if names.iter().filter(|n| **n == names[i]).count() < 2 {
            papers[i].key = names[i].clone();
            continue;
        }
        if legacy_keys.iter().filter(|key| **key == legacy_keys[i]).count() == 1 {
            papers[i].key = legacy_keys[i].clone();
        } else {
            // Distinct forms can round to the same legacy size. Keep their precise point dimensions.
            papers[i].key.push_str("pt");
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
/// must still be one the service lists, by its exact name, or no job is sent. → `{sent}`, or
/// `{background: true}` while the desktop's worker sends them.
pub(crate) fn send_script_prints(app: &mut VectorcraftApp, jobs: Vec<PreparedPrint>) -> Result<Value, String> {
    let service = app.services.print.as_mut().filter(|s| s.scripts_may_print()).ok_or(NO_SCRIPT_PRINTING)?;
    let listed: Vec<String> = service.printers().into_iter().map(|p| p.name).collect();
    if let Some(gone) = jobs.iter().find(|j| !listed.contains(&j.printer)) {
        return Err(format!("The printer {} is no longer installed: the script's print jobs were not sent", gone.printer));
    }
    let count = jobs.len();
    if let Some(submit) = service.shared_print() {
        return crate::background::run(
            app,
            true,
            "Printing from a script".into(),
            None,
            move |_| send_each(&mut |job| submit(job), &jobs).map(|notes| json!({ "notes": notes })),
            move |app, result| {
                let notes = result.inspect_err(|e| {
                    let failure = format!("{SCRIPT_PRINT_FAILED}: {e}");
                    let mut kept = app
                        .ui
                        .status_notes
                        .take()
                        .filter(|(status, notes)| *status == app.ui.status || notes.iter().any(|n| n.starts_with(SCRIPT_PRINT_FAILED)))
                        .map(|(_, notes)| notes)
                        .unwrap_or_default();
                    kept.insert(0, failure.clone());
                    io::show_with_notes(app, failure, kept);
                })?;
                let failed = app.ui.status_notes.clone().filter(|(_, notes)| notes.iter().any(|n| n.starts_with(SCRIPT_PRINT_FAILED)));
                if let Some((status, kept)) = failed {
                    io::show_with_notes(app, status, kept);
                } else if !app.ui.status.starts_with(SCRIPT_PRINT_FAILED) {
                    app.status(notes["notes"].as_array().and_then(|n| n.last()).and_then(Value::as_str).unwrap_or_default());
                }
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
        match submit(&PrintJob { printer: Some(&job.printer), title: &job.title, pdf: &job.pdf, paper: None, direct_pdf: false }) {
            Ok(note) => notes.push(note),
            Err(e) if sent == 0 => return Err(e),
            Err(e) => return Err(format!("{e} ({sent} of {} print jobs were sent)", jobs.len())),
        }
    }
    Ok(notes)
}

/// `file.print`'s `paper`: the printer driver's keyword for the paper (absent or null: none). Anything but printable
/// ASCII without spaces, `,`, `/`, `:`, `=`, `"`, `'` or `\`, up to 64 characters, is an error.
fn paper_param(p: &Value) -> Result<Option<String>, String> {
    match p.get("paper") {
        None | Some(Value::Null) => Ok(None),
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
    let printer = s("printer").filter(|n| !n.is_empty());
    let service = app.services.print.as_mut().ok_or("no print service")?;
    if let Some(submit) = service.shared_print() {
        let pending_printer = printer.clone();
        let mut pending = crate::background::run(
            app,
            true,
            format!("Printing {title}"),
            None,
            move |_| {
                submit(&PrintJob { printer: printer.as_deref(), title: &title, pdf: &pdf, paper: paper.as_deref(), direct_pdf })
                    .map(|note| json!({ "note": note, "printer": printer }))
            },
            move |app, result| {
                let receipt = result?;
                app.status(receipt.get("note").and_then(Value::as_str).unwrap_or_default());
                Ok(json!({ "printer": receipt["printer"], "printed": true }))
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
    let done = service.print(&PrintJob { printer: printer.as_deref(), title: &title, pdf: &pdf, paper: paper.as_deref(), direct_pdf })?;
    app.status(done);
    v["printer"] = json!(printer);
    v["printed"] = json!(true);
    Ok(v)
}
