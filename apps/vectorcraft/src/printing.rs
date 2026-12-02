//! Desktop printer transport. VectorCraft composes every page and copy before submission;
//! craft-print owns discovery and spooling.
use std::process::Command;
#[cfg(windows)]
use vectorcraft_ui_egui::print::DriverJob;
use vectorcraft_ui_egui::print::{Paper, Papers, PrintJob, PrintService, Printer};

mod direct_pdf;

#[derive(Default)]
pub struct SystemPrint {
    /// The paper-size lookup in flight, dropped when its worker answers or disconnects.
    papers: PaperLookup,
    #[cfg(windows)]
    parent: Option<isize>,
}

impl SystemPrint {
    pub fn new(window: &super::host_services::Parent) -> Self {
        #[cfg(windows)]
        {
            use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
            let parent = window.as_ref().and_then(|window| match window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
                _ => None,
            });
            Self { parent, ..Self::default() }
        }
        #[cfg(not(windows))]
        {
            let _ = window;
            Self::default()
        }
    }
}

impl PrintService for SystemPrint {
    fn printers(&mut self) -> Vec<Printer> {
        system::printers()
    }
    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        let note = system::print(job)?;
        Ok(sent(job.title, job.printer, &note))
    }
    fn shared_printers(&self) -> Option<vectorcraft_ui_egui::print::SharedPrintersFn> {
        Some(std::sync::Arc::new(system::queues))
    }
    fn shared_print(&self) -> Option<vectorcraft_ui_egui::print::SharedPrintFn> {
        Some(std::sync::Arc::new(|job| system::print(job).map(|note| sent(job.title, job.printer, &note))))
    }
    fn turns_landscape(&self) -> bool {
        // macOS's `lp` doesn't turn a landscape page to the paper: it cuts it off on upright
        // paper. craft-print turns each sheet to its own orientation on Windows.
        !cfg!(target_os = "macos")
    }
    fn has_setup(&self) -> bool {
        true
    }
    fn setup(&mut self, printer: Option<&str>) -> Result<(), String> {
        system::setup(printer)
    }
    fn has_driver_properties(&self) -> bool {
        craft::print::HAS_DRIVER_SETTINGS_DIALOG
    }
    #[cfg(windows)]
    fn driver_properties(&mut self, job: &mut DriverJob) -> Result<bool, String> {
        use vectorcraft_ui_egui::hang_beacon::{Activity, BEACON};
        let _waiting = BEACON.activity(Activity::Dialog);
        craft::print::driver_settings_dialog(job, self.parent).map_err(|error| error.to_string())
    }
    fn scripts_may_print(&self) -> bool {
        true
    }
    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        self.papers.poll(printer, fresh, std::time::Instant::now(), |printer| installed_papers(&printer))
    }
}

/// A paper-size read that waits for the worker before it.
type PaperRead = Box<dyn FnOnce(String) -> Vec<Paper> + Send>;

/// How long the newest still-running worker runs before a waiting read may start beside it, and how long a read waits
/// when no worker may start before its printer is given no paper sizes.
const PAPER_WAIT: std::time::Duration = std::time::Duration::from_secs(15);

/// The most paper-size workers alive at once, stalled ones included.
const PAPER_WORKERS: usize = 4;

/// The paper-size lookup: the printer it reads with its worker's channel, the read waiting to start with the time it
/// began waiting, and the start times and completion flags of its workers. A read starts when no worker runs, or when
/// the newest still-running worker has run [`PAPER_WAIT`] and fewer than [`PAPER_WORKERS`] are alive.
#[derive(Default)]
struct PaperLookup {
    current: Option<(String, std::sync::mpsc::Receiver<Vec<Paper>>)>,
    waiting: Option<(String, PaperRead, std::time::Instant)>,
    started: Vec<(std::time::Instant, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    workers: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// Marks a worker finished and counts it down when it ends, including when it panics.
struct WorkerDone(std::sync::Arc<std::sync::atomic::AtomicUsize>, std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for WorkerDone {
    fn drop(&mut self) {
        self.1.store(false, std::sync::atomic::Ordering::SeqCst);
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl PaperLookup {
    /// Poll the lookup of `printer`. A new lookup of `read` is wanted when `fresh` is set, when the one in flight or
    /// waiting reads another printer, or when none is in flight; the earlier one's answer is dropped. Only the newest
    /// waiting read starts, when the workers allow it at `now`. Each new or replacement read begins waiting at `now`.
    /// Finished workers do not delay a waiting read. A read that has waited [`PAPER_WAIT`] while
    /// [`PAPER_WORKERS`] workers stall is dropped, and the printer gets no paper sizes.
    fn poll(&mut self, printer: &str, fresh: bool, now: std::time::Instant, read: impl FnOnce(String) -> Vec<Paper> + Send + 'static) -> Papers {
        let wanted = self.waiting.as_ref().map(|(p, ..)| p).or(self.current.as_ref().map(|(p, _)| p));
        if fresh || wanted.is_none_or(|p| p != printer) {
            self.current = None;
            self.waiting = Some((printer.to_string(), Box::new(read), now));
        }
        self.started.retain(|(_, running)| running.load(std::sync::atomic::Ordering::SeqCst));
        let alive = self.workers.load(std::sync::atomic::Ordering::SeqCst);
        let may_start = alive == 0
            || (alive < PAPER_WORKERS && self.started.last().is_none_or(|(started, _)| now.saturating_duration_since(*started) >= PAPER_WAIT));
        if may_start && let Some((name, read, _)) = self.waiting.take() {
            let (send, receive) = std::sync::mpsc::channel();
            self.workers.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            let done = WorkerDone(self.workers.clone(), running.clone());
            let printer = name.clone();
            let spawned = std::thread::Builder::new().name("printer-papers".into()).spawn(move || {
                let worker = done;
                let papers = read(printer);
                worker.1.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = send.send(papers);
            });
            if spawned.is_err() {
                return Papers::Ready(Vec::new());
            }
            self.started.push((now, running));
            self.current = Some((name, receive));
        }
        if let Some((.., since)) = &self.waiting {
            if now.saturating_duration_since(*since) < PAPER_WAIT {
                return Papers::Pending;
            }
            self.waiting = None;
            return Papers::Ready(Vec::new());
        }
        let result = match self.current.as_ref().map(|(_, receive)| receive.try_recv()) {
            Some(Ok(papers)) => Papers::Ready(papers),
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return Papers::Pending,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => Papers::Ready(Vec::new()),
        };
        self.current = None;
        result
    }
}

/// Look up only an installed printer's own name.
fn installed_papers(printer: &str) -> Vec<Paper> {
    if printer.is_empty() || !system::printers().iter().any(|p| p.name == printer) {
        return Vec::new();
    }
    system::papers(printer)
}

/// The status after the job `title` went to `printer` (the default one without a name), with the
/// spooler's `note` when it gave one. Each message has text between its values, so a catalog can
/// match it and translate it. The note follows as its own sentence: a printer name can end in
/// parentheses ("HP LaserJet (Copy 1)"), and a note in parentheses would match that name.
fn sent(title: &str, printer: Option<&str>, note: &str) -> String {
    let to = printer.unwrap_or("the default printer");
    if note.is_empty() { format!("Sent “{title}” to {to}") } else { format!("Sent “{title}” to {to}. The spooler replied: {note}") }
}

mod system {
    use super::{Command, Paper, PrintJob, Printer};
    pub fn printers() -> Vec<Printer> {
        craft::print::printers().into_iter().map(Printer::from).collect()
    }
    /// The installed queues and the default one, without asking each driver for its capabilities.
    pub fn queues() -> Vec<Printer> {
        craft::print::printer_queues().into_iter().map(Printer::from).collect()
    }
    /// The paper sizes of an installed printer's driver: its CUPS PPD, or Windows' printer settings.
    pub fn papers(printer: &str) -> Vec<Paper> {
        #[cfg(windows)]
        {
            // The name goes in as an environment variable, never into the script's text.
            const SCRIPT: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.Drawing; $s = New-Object System.Drawing.Printing.PrinterSettings; \
                $s.PrinterName = $env:VC_PRINTER; foreach ($p in $s.PaperSizes) { \"$($p.RawKind)`t$($p.PaperName)`t$($p.Width)`t$($p.Height)\" }";
            use std::os::windows::process::CommandExt as _;
            // CREATE_NO_WINDOW: no console window opens over the app.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut command = Command::new("powershell.exe");
            command.args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT]).env("VC_PRINTER", printer).creation_flags(CREATE_NO_WINDOW);
            paper_output(&mut command).map(|out| vectorcraft_ui_egui::print::windows_papers(&String::from_utf8_lossy(&out))).unwrap_or_default()
        }
        #[cfg(not(windows))]
        {
            use std::io::Read as _;
            // CUPS queue names never hold `/`, so the name can't leave the PPD folder.
            if printer.contains(['/', '\\']) || printer.starts_with('.') {
                return Vec::new();
            }
            const PPD_CAP: u64 = 16 << 20;
            let mut bytes = Vec::new();
            let read = std::fs::File::open(format!("/etc/cups/ppd/{printer}.ppd")).and_then(|f| f.take(PPD_CAP).read_to_end(&mut bytes));
            if read.is_err() {
                return Vec::new();
            }
            vectorcraft_ui_egui::print::ppd_papers(&craft::print::ppd_text(&bytes))
        }
    }
    /// Drain output while polling the child, and stop discovery after ten seconds.
    #[cfg(windows)]
    fn paper_output(command: &mut Command) -> Option<Vec<u8>> {
        use std::io::Read as _;
        use std::process::Stdio;
        use std::time::{Duration, Instant};

        const LIMIT: Duration = Duration::from_secs(10);
        let started = Instant::now();
        let mut child = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let (send, receive) = std::sync::mpsc::channel();
        let stdout = child.stdout.take();
        let reader = std::thread::Builder::new().name("printer-paper-output".into()).spawn(move || {
            let mut bytes = Vec::new();
            // Retain at most 16 MiB, but drain the rest so the child can finish.
            let read = stdout.map(|mut out| {
                out.by_ref().take(16 << 20).read_to_end(&mut bytes)?;
                std::io::copy(&mut out, &mut std::io::sink())
            });
            let _ = send.send(read.and_then(Result::ok).map(|_| bytes));
        });
        if reader.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return if status.success() { receive.recv_timeout(LIMIT.saturating_sub(started.elapsed())).ok().flatten() } else { None };
                }
                Ok(None) if started.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(25)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
    pub fn print(job: &PrintJob) -> Result<String, String> {
        let settings = settings(job)?;
        if job.direct_pdf {
            return super::direct_pdf::print(job);
        }
        craft::print::submit(job.pdf, &settings).map_err(|e| e.to_string())
    }

    pub(crate) fn settings(job: &PrintJob) -> Result<craft::print::Job, String> {
        // Copies, layout, and marks are already in the PDF. The driver receives one copy at its
        // composed size, plus choices that were made for this exact queue.
        let mut settings = craft::print::Job { printer: job.printer.map(str::to_string), title: job.title.into(), ..Default::default() };
        if let Some(properties) = job.driver_settings {
            if job.direct_pdf || job.printer != Some(properties.printer()) {
                return Err("The job's printer properties do not match its print destination".into());
            }
            let choices = properties.choices();
            settings.grayscale = choices.grayscale.unwrap_or(false);
            settings.duplex = choices.duplex;
            settings.driver_settings = Some(properties.clone());
        }
        Ok(settings)
    }
    #[cfg(windows)]
    pub(crate) fn setup_command(printer: Option<&str>, default_printer: Option<&str>) -> Command {
        let target = printer.map(str::trim).filter(|p| !p.is_empty()).or_else(|| default_printer.map(str::trim).filter(|p| !p.is_empty()));
        if let Some(name) = target {
            let mut cmd = Command::new("rundll32.exe");
            cmd.args(["printui.dll,PrintUIEntry", "/e", "/n", name]);
            cmd
        } else {
            let mut cmd = Command::new("explorer");
            cmd.arg("ms-settings:printers");
            cmd
        }
    }
    pub fn setup(printer: Option<&str>) -> Result<(), String> {
        #[cfg(windows)]
        {
            let list = printers();
            let default = list.iter().find(|p| p.default).or_else(|| list.first()).map(|p| p.name.as_str());
            // Only an installed printer's own name reaches the command line: `printer` can come
            // from a command or MCP, and PrintUIEntry reads options from its arguments.
            let printer = printer.map(str::trim).filter(|p| list.iter().any(|q| q.name == *p));
            let mut cmd = setup_command(printer, default);
            match cmd.spawn() {
                Ok(_) => Ok(()),
                Err(_) => Command::new("explorer").arg("ms-settings:printers").spawn().map(|_| ()).map_err(|e| e.to_string()),
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = printer;
            Command::new("open")
                .arg("x-apple.systempreferences:com.apple.Print-Scan-Settings.extension")
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            if Command::new("system-config-printer").spawn().is_ok() {
                return Ok(());
            }
            let url = printer.map_or_else(|| "http://localhost:631/printers/".to_string(), |p| format!("http://localhost:631/printers/{p}"));
            Command::new("xdg-open").arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::system::setup_command;
    use std::ffi::OsStr;

    #[test]
    fn setup_command_uses_printui_for_specified_printer() {
        let cmd = setup_command(Some("Office Laser"), None);
        assert_eq!(cmd.get_program(), "rundll32.exe");
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(args, ["printui.dll,PrintUIEntry", "/e", "/n", "Office Laser"]);
    }

    #[test]
    fn setup_command_trims_whitespace_and_skips_empty() {
        let cmd = setup_command(Some("  "), Some("Default Proofer"));
        assert_eq!(cmd.get_program(), "rundll32.exe");
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(args, ["printui.dll,PrintUIEntry", "/e", "/n", "Default Proofer"]);
    }

    #[test]
    fn setup_command_falls_back_to_settings_when_no_printer() {
        let cmd = setup_command(None, None);
        assert_eq!(cmd.get_program(), "explorer");
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(args, ["ms-settings:printers"]);
    }
    #[test]
    fn exact_queue_uses_opaque_properties_without_repeating_composed_copies() {
        let mut bytes = vec![0x4b; 228];
        bytes[68..70].copy_from_slice(&220u16.to_le_bytes());
        bytes[70..72].copy_from_slice(&8u16.to_le_bytes());
        bytes[72..76].copy_from_slice(&(0x800u32 | 0x1000).to_le_bytes());
        bytes[92..94].copy_from_slice(&1i16.to_le_bytes());
        bytes[94..96].copy_from_slice(&3i16.to_le_bytes());
        let properties = craft::print::DriverSettings::new("Proofer", craft::print::rgb::DevMode::from_bytes(bytes).unwrap());
        let mut job = vectorcraft_ui_egui::print::PrintJob {
            printer: Some("Proofer"),
            title: "Proof",
            pdf: b"%PDF",
            direct_pdf: false,
            driver_settings: Some(&properties),
        };
        let request = super::system::settings(&job).unwrap();
        assert_eq!(request.printer.as_deref(), Some("Proofer"));
        assert_eq!(request.copies, 1);
        assert!(request.grayscale);
        assert_eq!(request.duplex, Some(craft::print::Duplex::ShortEdge));
        assert!(request.driver_settings == Some(properties.clone()));
        job.printer = Some("Office");
        assert!(super::system::settings(&job).is_err());
        job.printer = Some("Proofer");
        job.direct_pdf = true;
        assert!(super::system::settings(&job).is_err());
    }
}

#[cfg(test)]
mod paper_lookup_tests {
    use super::PaperLookup;
    use vectorcraft_ui_egui::print::{Paper, Papers};

    fn paper(key: &str) -> Vec<Paper> {
        vec![Paper { key: key.into(), label: key.into(), width: 100.0, height: 200.0 }]
    }

    /// The test clock: `secs` seconds after a fixed start.
    fn at(secs: u64) -> std::time::Instant {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        *START.get_or_init(std::time::Instant::now) + std::time::Duration::from_secs(secs)
    }

    /// Poll the lookup of `printer` at `now` until it answers.
    fn settle(lookup: &mut PaperLookup, printer: &str, now: std::time::Instant) -> Vec<Paper> {
        loop {
            match lookup.poll(printer, false, now, |_| panic!("polling starts no lookup")) {
                Papers::Ready(papers) => return papers,
                Papers::Pending => std::thread::yield_now(),
            }
        }
    }

    /// Start a fresh lookup of `printer` that answers `key`, and poll it until it answers.
    fn answer(lookup: &mut PaperLookup, printer: &str, key: &'static str) -> Vec<Paper> {
        match lookup.poll(printer, true, at(0), move |_| paper(key)) {
            Papers::Ready(papers) => papers,
            Papers::Pending => settle(lookup, printer, at(0)),
        }
    }

    /// A read that answers `key` once `gate` lets it.
    fn gated(key: &'static str) -> (std::sync::mpsc::Sender<()>, impl FnOnce(String) -> Vec<Paper> + Send + 'static) {
        let (open, gate) = std::sync::mpsc::channel::<()>();
        (open, move |_| {
            let _ = gate.recv();
            paper(key)
        })
    }

    #[test]
    fn a_fresh_lookup_drops_the_answer_of_an_earlier_one() {
        let mut lookup = PaperLookup::default();
        let (open, read) = gated("Old");
        assert!(matches!(lookup.poll("Card", true, at(0), read), Papers::Pending));
        let (other, read) = gated("Office");
        assert!(matches!(lookup.poll("Office", true, at(0), read), Papers::Pending));
        let _ = open.send(());
        let _ = other.send(());
        // Back on the card printer.
        assert_eq!(answer(&mut lookup, "Card", "New"), paper("New"));
        // The dialog opens again on the card printer while a lookup of it is still running.
        let (open, read) = gated("Stale");
        assert!(matches!(lookup.poll("Card", true, at(0), read), Papers::Pending));
        let _ = open.send(());
        assert_eq!(answer(&mut lookup, "Card", "Newer"), paper("Newer"));
    }

    #[test]
    fn a_stalled_lookup_holds_the_only_worker_while_the_printer_changes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut lookup = PaperLookup::default();
        let (open, read) = gated("Stalled");
        assert!(matches!(lookup.poll("Card", true, at(0), read), Papers::Pending));
        let started = std::sync::Arc::new(AtomicUsize::new(0));
        for (i, printer) in ["Office", "Card", "Office", "Plotter"].into_iter().cycle().take(40).enumerate() {
            let count = started.clone();
            let polled = lookup.poll(printer, i % 3 == 0, at(1), move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                paper("Changed")
            });
            assert!(matches!(polled, Papers::Pending), "{printer}");
            assert_eq!(lookup.workers.load(Ordering::SeqCst), 1, "only the stalled worker runs");
        }
        let _ = open.send(());
        // Only the newest choice is read, once the stalled worker ends.
        assert_eq!(settle(&mut lookup, "Plotter", at(2)), paper("Changed"));
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_waiting_read_starts_beside_a_worker_stalled_for_the_wait() {
        use std::sync::atomic::Ordering;
        let mut lookup = PaperLookup::default();
        let (card, read) = gated("Stalled");
        assert!(matches!(lookup.poll("Card", true, at(0), read), Papers::Pending));
        let (office, read) = gated("Office");
        assert!(matches!(lookup.poll("Office", false, at(1), read), Papers::Pending));
        assert!(matches!(lookup.poll("Office", false, at(14), |_| panic!("polling starts no lookup")), Papers::Pending));
        assert_eq!(lookup.workers.load(Ordering::SeqCst), 1, "the read waits while the worker is new");
        // The worker has stalled for the whole wait: the waiting read starts beside it.
        assert!(matches!(lookup.poll("Office", false, at(15), |_| panic!("polling starts no lookup")), Papers::Pending));
        assert_eq!(lookup.workers.load(Ordering::SeqCst), 2, "the waiting read starts beside the stalled worker");
        let _ = office.send(());
        assert_eq!(settle(&mut lookup, "Office", at(15)), paper("Office"));
        // The worker that answered counts itself down once its thread ends.
        while lookup.workers.load(Ordering::SeqCst) > 1 {
            std::thread::yield_now();
        }
        // The older worker has stalled long enough for another read to start immediately.
        let (next, began) = std::sync::mpsc::channel();
        let (open, read) = gated("Next");
        assert!(matches!(
            lookup.poll("Next", false, at(16), move |printer| {
                let _ = next.send(());
                read(printer)
            }),
            Papers::Pending
        ));
        assert_eq!(lookup.workers.load(Ordering::SeqCst), 2, "the next read starts without another wait");
        began.recv().expect("the next read started");
        let _ = open.send(());
        assert_eq!(settle(&mut lookup, "Next", at(16)), paper("Next"));
        drop(card);
    }

    #[test]
    fn a_printer_waiting_on_stalled_workers_gets_no_sizes_after_the_wait() {
        use std::sync::atomic::Ordering;
        let mut lookup = PaperLookup::default();
        let (card, read) = gated("Stalled");
        assert!(matches!(lookup.poll("Card", true, at(0), read), Papers::Pending));
        // More stalls fill the workers up to the limit, one wait apart.
        let mut stalls = vec![card];
        for (i, printer) in ["Plotter", "Scanner", "Fax"].into_iter().enumerate() {
            let (gate, read) = gated("Stalled");
            stalls.push(gate);
            assert!(matches!(lookup.poll(printer, true, at(30 + 15 * i as u64), read), Papers::Pending), "{printer}");
        }
        assert!(matches!(lookup.poll("Label", true, at(61), |_| panic!("no worker may start")), Papers::Pending));
        assert!(matches!(lookup.poll("Label", false, at(75), |_| panic!("polling starts no lookup")), Papers::Pending));
        // Reopening the same printer and choosing another printer each starts a new wait.
        assert!(matches!(lookup.poll("Label", true, at(76), |_| panic!("no worker may start")), Papers::Pending));
        assert!(matches!(lookup.poll("Photo", false, at(91), |_| panic!("no worker may start")), Papers::Pending));
        assert!(matches!(lookup.poll("Photo", false, at(105), |_| panic!("polling starts no lookup")), Papers::Pending));
        match lookup.poll("Photo", false, at(106), |_| panic!("polling starts no lookup")) {
            Papers::Ready(papers) => assert_eq!(papers, []),
            Papers::Pending => panic!("the wait for the stalled workers did not end"),
        }
        assert!(lookup.workers.load(Ordering::SeqCst) <= super::PAPER_WORKERS);
        // Once the stalled workers end, the next choice is read again.
        drop(stalls);
        let papers = match lookup.poll("Photo", true, at(107), |_| paper("Ready")) {
            Papers::Ready(papers) => papers,
            Papers::Pending => settle(&mut lookup, "Photo", at(107)),
        };
        assert_eq!(papers, paper("Ready"));
    }
}

#[cfg(test)]
mod turn_tests {
    use super::sent;

    #[test]
    fn a_printer_name_ending_in_parentheses_stays_whole_in_a_translation() {
        use vectorcraft_ui_egui::i18n::{Lang, LangExt, message};
        let Some(de) = Lang::from_code("de") else { panic!("no German catalog") };
        let printer = Some("HP LaserJet (Copy 1)");
        assert_eq!(message(de, &sent("Poster", printer, "")), "“Poster” an HP LaserJet (Copy 1) gesendet");
        assert_eq!(
            message(de, &sent("Poster", printer, "job 12")),
            "“Poster” an HP LaserJet (Copy 1) gesendet. Antwort der Druckwarteschlange: job 12"
        );
    }
}
