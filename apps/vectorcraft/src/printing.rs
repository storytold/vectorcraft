//! Desktop printer transport. VectorCraft composes every page and copy before submission;
//! craft-print owns discovery and spooling.
use std::process::Command;
use vectorcraft_ui_egui::print::{Paper, Papers, PrintJob, PrintService, Printer};

mod direct_pdf;

#[derive(Default)]
pub struct SystemPrint {
    /// The paper-size lookup in flight, dropped when its worker answers or disconnects.
    papers: PaperLookup,
}

impl PrintService for SystemPrint {
    fn printers(&mut self) -> Vec<Printer> {
        system::printers()
    }
    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        let note = system::print(job)?;
        Ok(sent(job.title, job.printer, &note))
    }
    fn shared_print(&self) -> Option<vectorcraft_ui_egui::print::SharedPrintFn> {
        Some(std::sync::Arc::new(|job| system::print(job).map(|note| sent(job.title, job.printer, &note))))
    }
    fn applies_paper(&self) -> bool {
        !cfg!(windows)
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
    fn scripts_may_print(&self) -> bool {
        true
    }
    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        self.papers.poll(printer, fresh, |printer| installed_papers(&printer))
    }
}

/// The paper-size lookup in flight: the printer it reads and its worker's channel.
#[derive(Default)]
struct PaperLookup(Option<(String, std::sync::mpsc::Receiver<Vec<Paper>>)>);

impl PaperLookup {
    /// Poll the lookup of `printer`. A new lookup runs `read` on a worker when `fresh` is set, when the one in flight
    /// reads another printer, or when none is in flight; the earlier one's answer is dropped.
    fn poll(&mut self, printer: &str, fresh: bool, read: impl FnOnce(String) -> Vec<Paper> + Send + 'static) -> Papers {
        if fresh || self.0.as_ref().is_none_or(|(p, _)| p != printer) {
            let (send, receive) = std::sync::mpsc::channel();
            let name = printer.to_string();
            let _ = std::thread::Builder::new().name("printer-papers".into()).spawn(move || {
                let _ = send.send(read(name));
            });
            self.0 = Some((printer.to_string(), receive));
        }
        let result = match self.0.as_ref().map(|(_, receive)| receive.try_recv()) {
            Some(Ok(papers)) => Papers::Ready(papers),
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return Papers::Pending,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => Papers::Ready(Vec::new()),
        };
        self.0 = None;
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
            let papers = if read.is_ok() { vectorcraft_ui_egui::print::ppd_papers(&craft::print::ppd_text(&bytes)) } else { Vec::new() };
            if !papers.is_empty() {
                return papers;
            }
            // A driverless or remote queue has no PPD here: `lpoptions` asks the queue's server for its sizes.
            let mut command = Command::new("lpoptions");
            command.args(["-p", printer, "-l"]);
            let papers = paper_output(&mut command)
                .map(|out| vectorcraft_ui_egui::print::lpoptions_papers(&String::from_utf8_lossy(&out)))
                .unwrap_or_default();
            if !papers.is_empty() {
                return papers;
            }
            // A queue whose server has no PPD either: its IPP `media-supported` attribute, from the scheduler CUPS uses.
            let port = vectorcraft_ui_egui::print::ipp_port(std::env::var("IPP_PORT").ok().as_deref());
            // With no server named, CUPS uses its domain socket when it exists, and `localhost` on `IPP_PORT` otherwise.
            let server = cups_server().or_else(|| {
                let sockets = ["/private/var/run/cupsd", "/run/cups/cups.sock", "/var/run/cups/cups.sock"];
                (!sockets.iter().any(|s| std::path::Path::new(s).exists())).then(|| "localhost".to_string())
            });
            let Some(uri) = vectorcraft_ui_egui::print::ipp_queue_uri(server.as_deref(), port, printer) else { return papers };
            use std::io::Write as _;
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let test_path =
                std::env::temp_dir().join(format!("vectorcraft-printer-papers-{}-{}.test", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            let Ok(mut test) = std::fs::File::options().write(true).create_new(true).open(&test_path) else { return papers };
            let written = test.write_all(
                b"{\n\
                VERSION 1.1\n\
                OPERATION Get-Printer-Attributes\n\
                GROUP operation-attributes-tag\n\
                ATTR charset attributes-charset utf-8\n\
                ATTR language attributes-natural-language en\n\
                ATTR uri printer-uri $uri\n\
                ATTR keyword requested-attributes media-supported\n\
                STATUS successful-ok\n\
                }\n",
            );
            drop(test);
            if written.is_err() {
                let _ = std::fs::remove_file(&test_path);
                return papers;
            }
            let mut command = Command::new("ipptool");
            command.args(["-T", "10", "-tv", &uri]).arg(&test_path);
            let output = paper_output(&mut command);
            let _ = std::fs::remove_file(&test_path);
            output.map(|out| vectorcraft_ui_egui::print::ipp_papers(&String::from_utf8_lossy(&out))).unwrap_or_default()
        }
    }
    /// The scheduler CUPS clients use: `CUPS_SERVER`, else the `ServerName` of `~/.cups/client.conf` or
    /// `/etc/cups/client.conf`; `None` for the local default. macOS does not read `ServerName`
    /// (https://openprinting.github.io/cups/doc/man-client.conf.html), so there only `CUPS_SERVER` counts.
    #[cfg(not(windows))]
    fn cups_server() -> Option<String> {
        if let Some(server) = std::env::var("CUPS_SERVER").ok().filter(|s| !s.trim().is_empty()) {
            return Some(server.trim().to_string());
        }
        if cfg!(target_os = "macos") {
            return None;
        }
        let home = std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".cups/client.conf"));
        home.into_iter().chain([std::path::PathBuf::from("/etc/cups/client.conf")]).find_map(|path| {
            use std::io::Read as _;
            let mut text = String::new();
            std::fs::File::open(path).and_then(|f| f.take(1 << 16).read_to_string(&mut text)).ok()?;
            client_conf_server_name(&text)
        })
    }
    /// The last `ServerName` in a `client.conf`. CUPS (`cupsFileGetConf`) looks only at the first `#` on a
    /// line: unescaped, it starts a comment that runs to the end of the line; as `\#`, the backslash is
    /// dropped and the rest of the line is kept as written.
    #[cfg(not(windows))]
    pub(super) fn client_conf_server_name(text: &str) -> Option<String> {
        text.lines().rev().find_map(|line| {
            let kept = match line.find('#') {
                Some(at) if line[..at].ends_with('\\') => format!("{}{}", &line[..at - 1], &line[at..]),
                Some(at) => line[..at].to_string(),
                None => line.to_string(),
            };
            let (key, value) = kept.trim().split_once(char::is_whitespace)?;
            (key.eq_ignore_ascii_case("ServerName") && !value.trim().is_empty()).then(|| value.trim().to_string())
        })
    }
    /// Drain output while polling the child, and stop discovery after ten seconds.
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
        if job.direct_pdf {
            return super::direct_pdf::print(job);
        }
        craft::print::submit(job.pdf, &settings(job)).map_err(|e| e.to_string())
    }
    /// The spooler's settings for `job`. Copies, layout, marks and colour management are already in the PDF. Preserve
    /// its physical sheet size and the queue's duplex default without printing copies twice. The driver's paper
    /// keyword goes to CUPS as `media`, so the queue feeds the paper the job was laid out for.
    pub(crate) fn settings(job: &PrintJob) -> craft::print::Job {
        let options = job.paper.map(|paper| ("media".to_string(), paper.to_string())).into_iter().collect();
        craft::print::Job { printer: job.printer.map(str::to_string), title: job.title.into(), options, ..Default::default() }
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
}

#[cfg(test)]
mod paper_lookup_tests {
    use super::PaperLookup;
    use vectorcraft_ui_egui::print::{Paper, Papers};

    fn paper(key: &str) -> Vec<Paper> {
        vec![Paper { key: key.into(), label: key.into(), width: 100.0, height: 200.0 }]
    }

    /// Start a fresh lookup of `printer` that answers `key`, and poll it until it answers.
    fn answer(lookup: &mut PaperLookup, printer: &str, key: &'static str) -> Vec<Paper> {
        let mut polled = lookup.poll(printer, true, move |_| paper(key));
        loop {
            match polled {
                Papers::Ready(papers) => return papers,
                Papers::Pending => std::thread::yield_now(),
            }
            polled = lookup.poll(printer, false, |_| panic!("polling starts no lookup"));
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
        assert!(matches!(lookup.poll("Card", true, read), Papers::Pending));
        let (other, read) = gated("Office");
        assert!(matches!(lookup.poll("Office", true, read), Papers::Pending));
        let _ = open.send(());
        let _ = other.send(());
        // Back on the card printer.
        assert_eq!(answer(&mut lookup, "Card", "New"), paper("New"));
        // The dialog opens again on the card printer while a lookup of it is still running.
        let (open, read) = gated("Stale");
        assert!(matches!(lookup.poll("Card", true, read), Papers::Pending));
        let _ = open.send(());
        assert_eq!(answer(&mut lookup, "Card", "Newer"), paper("Newer"));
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

#[cfg(all(test, not(windows)))]
mod client_conf_tests {
    use super::system::client_conf_server_name;

    #[test]
    fn server_name_drops_a_trailing_comment_and_keeps_an_escaped_hash() {
        assert_eq!(client_conf_server_name("ServerName print.example.com\n").as_deref(), Some("print.example.com"));
        assert_eq!(client_conf_server_name("ServerName print.example.com # office\n").as_deref(), Some("print.example.com"));
        assert_eq!(client_conf_server_name("ServerName print.example.com#office\n").as_deref(), Some("print.example.com"));
        assert_eq!(client_conf_server_name("ServerName /run/cups\\#1.sock\n").as_deref(), Some("/run/cups#1.sock"));
        // After an escaped first `#`, a later `#` stays as written.
        assert_eq!(client_conf_server_name("ServerName a\\#b#c\n").as_deref(), Some("a#b#c"));
        // A later line that is only a comment, or a directive whose value is all comment, leaves the earlier one.
        assert_eq!(client_conf_server_name("ServerName a.example\n# ServerName b.example\nServerName # none\n").as_deref(), Some("a.example"));
        assert_eq!(client_conf_server_name("ServerName a.example\nServerName b.example\n").as_deref(), Some("b.example"));
    }
}

#[cfg(test)]
mod job_settings_tests {
    use super::system::settings;
    use vectorcraft_ui_egui::print::PrintJob;

    fn job(paper: Option<&str>) -> PrintJob<'_> {
        PrintJob { printer: Some("Card"), title: "Badge", pdf: b"%PDF", paper, direct_pdf: false }
    }

    #[test]
    fn the_chosen_paper_goes_to_cups_as_media() {
        let args = craft::print::lp_args(&settings(&job(Some("CR80"))));
        assert!(args.windows(2).any(|w| w == ["-o", "media=CR80"]), "{args:?}");
        assert!(args.windows(2).any(|w| w == ["-d", "Card"]), "{args:?}");
    }

    #[test]
    fn without_a_paper_the_queue_keeps_its_own() {
        let args = craft::print::lp_args(&settings(&job(None)));
        assert!(!args.iter().any(|a| a.starts_with("media=")), "{args:?}");
    }
}
