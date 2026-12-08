//! Printing through the platform. The host app installs a [`PrintService`] ([`crate::Services`]):
//! the desktop hands the job to the system's print spooler, the web to the browser's print dialog.
//! `file.print` with settings sends the engine's print-ready PDF (`file.print` in the engine) to
//! it, or saves the PDF when asked to (`toFile`, `path`) or when there is no print service; a
//! PostScript file (`format: "postscript"`, or a `.ps` path) is always saved. `print.printers`
//! lists the printers, `print.printerOptions` a printer's driver options (the paper tray, the
//! media type…), which the print settings keep (`printerOptions`) and the job carries.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;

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
    /// Send the PDF to the printer's own PDF interpreter over its RAW TCP port instead of
    /// spooling it through the platform driver (Windows).
    pub direct_pdf: bool,
    /// The printer driver's job options (keyword, choice), such as `InputSlot` → `Tray2`: only
    /// options the printer offers, each with one of its choices ([`checked_options`]).
    pub options: &'a [(String, String)],
}

/// Submission callable from the desktop background worker.
pub type SharedPrintFn = std::sync::Arc<dyn Fn(&PrintJob<'_>) -> Result<String, String> + Send + Sync>;

/// The platform's printing ([`crate::Services::print`]).
pub trait PrintService {
    /// The printers the system knows (none: only the default one, or the browser's dialog).
    fn printers(&mut self) -> Vec<Printer>;
    /// Send `job` to its printer → what happened, for the status bar.
    fn print(&mut self, job: &PrintJob) -> Result<String, String>;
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
    /// The driver's job options of `printer` (the paper tray, the media type…), each with its
    /// choices and the printer's current one; none where the platform has no such list (Windows,
    /// the browser). Reads the system, so call it when the printer changes, not every frame.
    fn printer_options(&mut self, _printer: &str) -> Vec<PrinterOption> {
        Vec::new()
    }
    /// Whether Setup… can open the system's printer settings.
    fn has_setup(&self) -> bool {
        false
    }
    /// Setup…: open the system's settings of `printer` (`None`: the printers).
    fn setup(&mut self, _printer: Option<&str>) -> Result<(), String> {
        Err("there are no printer settings to open here".into())
    }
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
    let list = service.printers();
    list.iter().find(|p| p.default).or(list.first()).map(|p| p.name.clone()).filter(|n| !n.is_empty())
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
    let mut q = json!({});
    for k in ["preset", "settings", "format", "level", "flattenerPreset"] {
        if let Some(v) = p.get(k).filter(|v| !v.is_null()) {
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
    let data = v.as_object_mut().and_then(|o| o.remove("dataBase64"));
    let pdf = data.as_ref().and_then(Value::as_str).and_then(vectorcraft_format::base64_decode).ok_or("the print job has no data")?;
    let title = app.session.active().map(|d| d.title()).unwrap_or_default();
    let printer = s("printer").filter(|n| !n.is_empty());
    let direct_pdf = p.get("directPdf").and_then(Value::as_bool).unwrap_or(false);
    let service = app.services.print.as_mut().ok_or("no print service")?;
    // The driver options go to the queue as the printer offers them.
    let chosen = v.as_object_mut().and_then(|o| o.remove("printerOptions")).and_then(|o| o.as_object().cloned()).unwrap_or_default();
    let CheckedOptions { send: options, ignored } = if chosen.is_empty() {
        Default::default()
    } else {
        let name = printer.clone().or_else(|| default_printer(service.as_mut()));
        let offered = name.as_deref().map(|n| service.printer_options(n)).unwrap_or_default();
        checked_options(name.as_deref().unwrap_or("the default printer"), &offered, &chosen)?
    };
    if !options.is_empty() {
        v["printerOptions"] = Value::Object(options.iter().map(|(k, c)| (k.clone(), json!(c))).collect());
    }
    if !ignored.is_empty() {
        v["ignoredPrinterOptions"] = json!(ignored);
    }
    // Shown instead of the spooler's reply: the catalogs translate a status as a whole.
    let ignored_note = (!ignored.is_empty()).then(|| format!("Printed without the printer options it doesn't offer: {}", ignored.join(", ")));
    if let Some(submit) = service.shared_print() {
        let pending_printer = printer.clone();
        let mut pending = crate::background::run(
            app,
            true,
            format!("Printing {title}"),
            None,
            move |_| {
                submit(&PrintJob { printer: printer.as_deref(), title: &title, pdf: &pdf, direct_pdf, options: &options })
                    .map(|note| json!({ "note": note, "printer": printer }))
            },
            move |app, result| {
                let receipt = result?;
                let note = receipt.get("note").and_then(Value::as_str).unwrap_or_default();
                app.status(ignored_note.as_deref().unwrap_or(note));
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
    let done = service.print(&PrintJob { printer: printer.as_deref(), title: &title, pdf: &pdf, direct_pdf, options: &options })?;
    app.status(ignored_note.unwrap_or(done));
    v["printer"] = json!(printer);
    v["printed"] = json!(true);
    Ok(v)
}
