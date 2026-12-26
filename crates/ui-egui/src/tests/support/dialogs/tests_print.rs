/// What the mock service was sent: (printer, title, PDF).
type Jobs = Rc<RefCell<Vec<(Option<String>, String, Vec<u8>)>>>;

/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

struct MockPrint(Jobs);

impl PrintService for MockPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office"), Printer::new("Proofer").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push((job.printer.map(str::to_string), job.title.to_string(), job.pdf.to_vec()));
        Ok(format!("Sent to {}", job.printer.unwrap_or("the default printer")))
    }
}

/// An app with three 120 × 90 artboards and a rectangle, printing through the mock.
fn app() -> (VectorcraftApp, Jobs) {
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(MockPrint(jobs.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90, "artboards": 3})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    (app, jobs)
}

fn pages(pdf: &[u8]) -> usize {
    vectorcraft_pdf::info(pdf, None).unwrap().pages.len()
}

/// A paper size as craft-print lists it for a Windows driver, in micrometers.
fn driver_size(name: &str, width: u32, height: u32) -> craft::print::WindowsPaperSize {
    let mut size = craft::print::WindowsPaperSize::default();
    size.name = name.into();
    size.width = width;
    size.height = height;
    size
}

/// The driver sizes in `out`: a name, a width and a height in hundredths of an inch on each line, between tabs.
fn driver_sizes(out: &str) -> Vec<craft::print::WindowsPaperSize> {
    out.lines()
        .map(|line| {
            let [name, width, height] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("not a name and two sides: {line:?}") };
            let um = |side: &str| side.parse::<u32>().unwrap() * 254;
            driver_size(name, um(width), um(height))
        })
        .collect()
}

/// What the paper-keyword service was asked to print on: each job's paper.
type SentPapers = Rc<RefCell<Vec<Option<String>>>>;

/// One printer, Card, whose driver lists US Letter and a CR80 card, and which keeps each job's paper keyword.
struct KeywordPrint(SentPapers, bool);

impl PrintService for KeywordPrint {
    fn applies_paper(&self) -> bool {
        self.1
    }

    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true), Printer::new("Slow")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push(job.paper.map(str::to_string));
        Ok("Sent".into())
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        if printer == "Slow" {
            return Papers::Pending;
        }
        let paper = |key: &str, label: &str, width, height| crate::print::Paper { key: key.into(), label: label.into(), width, height, saved: false };
        Papers::Ready(vec![paper("Letter", "US Letter", 612.0, 792.0), paper("CR80", "CR80 Card", 153.0, 243.0)])
    }
}

/// What a queue that makes the copies was sent: each job's (copies, collate, pages in its PDF).
type Copies = std::sync::Arc<std::sync::Mutex<Vec<(u32, bool, usize)>>>;

/// A print queue that makes the copies; `shared` submits on the desktop's worker.
struct CopyQueue {
    sent: Copies,
    shared: bool,
}

impl PrintService for CopyQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        submit_copy_job(&self.sent, job)
    }

    fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
        let sent = self.sent.clone();
        self.shared.then(|| {
            let submit: crate::print::SharedPrintFn = std::sync::Arc::new(move |job| submit_copy_job(&sent, job));
            submit
        })
    }

    fn makes_copies(&self) -> bool {
        true
    }

    fn scripts_may_print(&self) -> bool {
        true
    }
}

fn submit_copy_job(sent: &Copies, job: &PrintJob) -> Result<String, String> {
    if job.printer == Some("Offline") {
        return Err("Printer offline".into());
    }
    sent.lock().unwrap().push((job.copies, job.collate, pages(job.pdf)));
    Ok("Sent".into())
}

pub(super) fn linked_print_document(app: &mut VectorcraftApp, dir: &vectorcraft_testkit::TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let source = dir.join("photo.png");
    let saved = dir.join("print.vectorcraft");
    image::RgbaImage::from_pixel(600, 300, image::Rgba([180, 20, 40, 255])).save(&source).unwrap();
    app.session.execute("file.new", &json!({"width": 120, "height": 90})).unwrap();
    let placed = app.session.execute("file.place", &json!({"path": source, "at": [60, 45]})).unwrap();
    assert_eq!(placed["linked"], true);
    app.session.execute("document.save", &json!({"path": saved})).unwrap();
    (source, saved)
}

/// What the driver-options service was sent: (printer, driver options).
type OptionJobs = Rc<RefCell<Vec<(Option<String>, Vec<(String, String)>)>>>;

/// A print service whose printers have driver options, as a CUPS printer's PPD gives them: Office has a paper
/// tray and a media type, Proofer (the default) only a media type with other choices.
struct DriverOptions {
    jobs: OptionJobs,
    default_proofer: bool,
    pending: Rc<Cell<bool>>,
}

impl PrintService for DriverOptions {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office"), Printer::new("Proofer").is_default(self.default_proofer)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.jobs.borrow_mut().push((job.printer.map(str::to_string), job.options.to_vec()));
        Ok(format!("Sent to {}", job.printer.unwrap_or("the default printer")))
    }

    fn printer_options(&mut self, printer: &str) -> Vec<crate::print::PrinterOption> {
        let option = |key: &str, label: &str, choices: &[(&str, &str)]| crate::print::PrinterOption {
            key: key.into(),
            label: label.into(),
            group: "General".into(),
            choices: choices.iter().map(|(c, l)| (c.to_string(), l.to_string())).collect(),
            default: choices[0].0.into(),
        };
        match printer {
            "Office" => vec![
                option("InputSlot", "Paper Source", &[("Tray1", "Tray 1"), ("Tray2", "Tray 2")]),
                option("MediaType", "Media Type", &[("Plain", "Plain Paper"), ("Glossy", "Glossy Paper")]),
            ],
            "Proofer" => vec![option("MediaType", "Media Type", &[("Plain", "Plain Paper"), ("Matte", "Matte Paper")])],
            _ => vec![],
        }
    }

    fn poll_printer_options(&mut self, printer: &str, _fresh: bool) -> crate::print::PrinterLookup<Vec<crate::print::PrinterOption>> {
        if self.pending.get() { crate::print::PrinterLookup::Pending } else { crate::print::PrinterLookup::Ready(self.printer_options(printer)) }
    }
}

/// An app with one artboard and a rectangle, printing through [`DriverOptions`].
fn driver_app() -> (VectorcraftApp, OptionJobs) {
    let jobs = OptionJobs::default();
    let service = DriverOptions { jobs: jobs.clone(), default_proofer: true, pending: Rc::default() };
    let services = Services { print: Some(Box::new(service)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    (app, jobs)
}
