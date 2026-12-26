//! File → Print: the Print dialog hosted on the window (Print and Done, the preview's drag), the
//! print service it prints through (a mock here) and the PDF it saves without one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use craft::print::ui::Printer;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_engine::Session;

use crate::print::{Papers, PrintJob, PrintService};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/dialogs/tests_print.rs");

#[test]
fn a_ppd_lists_its_paper_dimensions_by_name() {
    let ppd = "*OpenUI *PageSize/Media Size: PickOne\r\n\
        *PageSize Letter/US Letter: \"<</PageSize[612 792]>>setpagedevice\"\r\n\
        *PageSize CR80/CR80 Card: \"<</PageSize[153 243]>>setpagedevice\"\r\n\
        *CloseUI: *PageSize\r\n\
        *PaperDimension Letter: \"612 792\"\r\n\
        *PaperDimension CR80: \"153 243\"\r\n\
        *PaperDimension CR80: \"100 100\"\r\n\
        *PaperDimension Label/25 mm Label: \"70 70\"\r\n\
        *PaperDimension Speck/Speck: \"2 2\"\r\n\
        *PaperDimension Bad: \"612\"\r\n\
        *PaperDimension Roll/Banner Roll: \"612 14400\"\r\n";
    let papers = crate::print::ppd_papers(ppd);
    let got: Vec<(&str, &str, f64, f64)> = papers.iter().map(|p| (p.key.as_str(), p.label.as_str(), p.width, p.height)).collect();
    // Label stock under an inch is listed. The repeated CR80, a size below 3 pt and a line without a height are
    // left out.
    assert_eq!(
        got,
        [
            ("Letter", "US Letter", 612.0, 792.0),
            ("CR80", "CR80 Card", 153.0, 243.0),
            ("Label", "25 mm Label", 70.0, 70.0),
            ("Roll", "Banner Roll", 612.0, 14400.0)
        ]
    );
}

#[test]
fn windows_paper_sizes_are_read_in_hundredths_of_an_inch() {
    let sizes = [
        driver_size("Letter", 215_900, 279_400),
        driver_size("Card", 54_000, 85_600),
        driver_size("Banner", 215_900, 508_000),
        driver_size(" ", 54_000, 85_600),
        driver_size("Tiny", 2_540, 2_540),
        driver_size("Speck", 1_016, 1_016),
    ];
    let papers = crate::print::windows_papers(&sizes);
    let got: Vec<(&str, &str, f64, f64)> = papers.iter().map(|p| (p.key.as_str(), p.label.as_str(), p.width, p.height)).collect();
    // The size with a blank name and Speck, under 3 pt, are left out.
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!((got[0].0, got[0].1), ("Letter", "Letter"));
    assert!((got[0].2 - 612.0).abs() < 1e-9 && (got[0].3 - 792.0).abs() < 1e-9);
    assert_eq!((got[1].0, got[1].1), ("Card", "Card"));
    assert!((got[1].2 - 213.0 * 0.72).abs() < 1e-9 && (got[1].3 - 337.0 * 0.72).abs() < 1e-9, "{:?}", got[1]);
    assert_eq!((got[2].0, got[2].1), ("Banner", "Banner"));
    // A tenth of an inch (7.2 pt) is listed.
    assert_eq!((got[3].0, got[3].1), ("Tiny", "Tiny"));
    assert!((got[3].2 - 7.2).abs() < 1e-9 && (got[3].3 - 7.2).abs() < 1e-9, "{:?}", got[3]);
}

#[test]
fn a_windows_paper_side_is_cut_to_tenths_of_a_millimeter_before_it_is_rounded() {
    // The key of a size whose name another size shares holds the size in hundredths of an inch.
    // Rounding 104775 µm and 98425 µm without the cut gives 413 and 388.
    let sizes = [
        driver_size("Envelope", 104_775, 241_300),
        driver_size("Envelope", 98_425, 190_500),
        driver_size("Envelope", 210_000, 297_000),
        driver_size("Envelope", 215_900, 279_400),
    ];
    let papers = crate::print::windows_papers(&sizes);
    let keys: Vec<&str> = papers.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["Envelope\t412x950", "Envelope\t387x750", "Envelope\t827x1169", "Envelope\t850x1100"]);
}

#[test]
fn a_queue_without_a_ppd_lists_the_paper_sizes_lpoptions_reports() {
    let out = "ColorModel/Color Mode: Gray *RGB\n\
        PageSize/Media Size: *Letter A4 Legal na_index-4x6_4x6in iso_a5_148x210mm B5 ISOB4 Custom.WIDTHxHEIGHT Unknown Letter\r\n\
        media/Media: om_cr80_54x85.6mm om_label_25x25mm tiny_1x1mm\n\
        InputSlot/Source: *Auto Tray1\n";
    let papers = crate::print::lpoptions_papers(out);
    let got: Vec<(&str, i64, i64)> = papers.iter().map(|p| (p.key.as_str(), p.width.round() as i64, p.height.round() as i64)).collect();
    // The custom size, the keyword of unknown size, the repeated Letter and a size below 3 pt are left out; 25 mm
    // label stock is listed.
    assert_eq!(
        got,
        [
            ("Letter", 612, 792),
            ("A4", 595, 842),
            ("Legal", 612, 1008),
            ("na_index-4x6_4x6in", 288, 432),
            ("iso_a5_148x210mm", 420, 595),
            // CUPS names the JIS B sizes B4 and B5, and the ISO ones ISOB4 and ISOB5.
            ("B5", 516, 729),
            ("ISOB4", 709, 1001),
            ("om_cr80_54x85.6mm", 153, 243),
            ("om_label_25x25mm", 71, 71)
        ]
    );
    assert!(crate::print::lpoptions_papers("PageSize: \nbroken\nInputSlot: *A4\n").is_empty());
}

#[test]
fn a_queue_without_any_ppd_lists_the_media_its_ipp_attributes_report() {
    let out = "\"get-printer-attributes.test\":\n\
        \x20       media-default (keyword) = na_letter_8.5x11in\n\
        \x20       media-supported (1setOf keyword) = na_letter_8.5x11in,iso_a4_210x297mm,custom_min_1x1in,oe_photo-l_3.5x5in,na_letter_8.5x11in\r\n\
        \x20       media-ready (1setOf keyword) = iso_a5_148x210mm\n";
    let papers = crate::print::ipp_papers(out);
    let got: Vec<(&str, i64, i64)> = papers.iter().map(|p| (p.key.as_str(), p.width.round() as i64, p.height.round() as i64)).collect();
    // Only media-supported counts; the custom range and the repeated Letter are left out.
    assert_eq!(got, [("na_letter_8.5x11in", 612, 792), ("iso_a4_210x297mm", 595, 842), ("oe_photo-l_3.5x5in", 252, 360)]);
    assert!(crate::print::ipp_papers("media-supported (1setOf keyword) = \n").is_empty());
}

#[test]
fn the_ipp_lookup_asks_the_scheduler_cups_uses_for_the_queue() {
    use crate::print::ipp_queue_uri;
    assert_eq!(ipp_queue_uri(None, None, "Office+Color").as_deref(), Some("ipp://localhost/printers/Office%2BColor"));
    assert_eq!(ipp_queue_uri(Some(" "), None, "Lab").as_deref(), Some("ipp://localhost/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("print.example.com:631/version=1.1"), None, "Lab").as_deref(), Some("ipp://print.example.com:631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("/run/cups/cups.sock"), None, "Lab"), None, "a domain socket has no URI");
    assert_eq!(ipp_queue_uri(None, None, ""), None);
}

#[test]
fn the_ipp_lookup_uses_ipp_port_for_a_server_without_a_port() {
    use crate::print::{ipp_port, ipp_queue_uri};
    assert_eq!(ipp_queue_uri(Some("print.example.com"), Some(8631), "Lab").as_deref(), Some("ipp://print.example.com:8631/printers/Lab"));
    assert_eq!(
        ipp_queue_uri(None, Some(8631), "Lab").as_deref(),
        Some("ipp://localhost/printers/Lab"),
        "with no server named, CUPS uses its domain socket, not IPP_PORT"
    );
    assert_eq!(
        ipp_queue_uri(Some("print.example.com:631"), Some(8631), "Lab").as_deref(),
        Some("ipp://print.example.com:631/printers/Lab"),
        "a port in the server name wins"
    );
    assert_eq!(ipp_queue_uri(Some("[::1]"), Some(8631), "Lab").as_deref(), Some("ipp://[::1]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("[::1]:632"), Some(8631), "Lab").as_deref(), Some("ipp://[::1]:632/printers/Lab"));
    assert_eq!(ipp_port(Some("8631")), Some(8631));
    for invalid in [None, Some(""), Some("0"), Some("70000"), Some("ipp")] {
        assert_eq!(ipp_port(invalid), None, "{invalid:?}");
    }
    assert_eq!(ipp_queue_uri(Some("print.example.com"), ipp_port(Some("x")), "Lab").as_deref(), Some("ipp://print.example.com/printers/Lab"));
}

#[test]
fn a_bare_ipv6_server_gets_brackets_in_the_queue_uri() {
    use crate::print::ipp_queue_uri;
    assert_eq!(ipp_queue_uri(Some("2001:db8::beef"), None, "Lab").as_deref(), Some("ipp://[2001:db8::beef]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("2001:db8::beef"), Some(8631), "Lab").as_deref(), Some("ipp://[2001:db8::beef]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe/version=1.1"), None, "Lab").as_deref(), Some("ipp://[fd00::cafe]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe:8631"), None, "Lab").as_deref(), Some("ipp://[fd00::cafe]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe:8631"), Some(631), "Lab").as_deref(), Some("ipp://[fd00::cafe]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fe80::abcd%eth0"), None, "Lab").as_deref(), Some("ipp://[fe80::abcd%25eth0]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("print.example.com:8631"), Some(631), "Lab").as_deref(), Some("ipp://print.example.com:8631/printers/Lab"));
}

#[test]
fn ipp_port_completes_a_server_named_without_a_port() {
    use crate::print::server_with_ipp_port;
    assert_eq!(server_with_ipp_port("localhost", Some(8631)), "localhost:8631");
    assert_eq!(server_with_ipp_port("localhost/version=1.1", Some(8631)), "localhost:8631/version=1.1");
    assert_eq!(server_with_ipp_port("fd00::cafe", Some(8631)), "[fd00::cafe]:8631");
    assert_eq!(server_with_ipp_port("2001:db8::1", Some(8631)), "2001:db8::1", "CUPS reads a last group of digits as the port");
    assert_eq!(server_with_ipp_port("[::1]", Some(8631)), "[::1]:8631");
    assert_eq!(server_with_ipp_port("localhost:631", Some(8631)), "localhost:631", "a port in the server name wins");
    assert_eq!(server_with_ipp_port("[::1]:631", Some(8631)), "[::1]:631");
    assert_eq!(server_with_ipp_port("/run/cups/cups.sock", Some(8631)), "/run/cups/cups.sock", "a domain socket has no port");
    assert_eq!(server_with_ipp_port("localhost", None), "localhost");
}

#[test]
fn windows_paper_sizes_that_share_a_name_are_all_listed() {
    // A driver form whose name looks like a size suffix is a size of its own.
    let out = "Custom\t400\t600\nCustom\t500\t1181\nCustom\t400\t600\nCustom 500x1181\t520\t720\nCustom (4 x 6 in)\t300\t300\n";
    let papers = crate::print::windows_papers(&driver_sizes(out));
    let labels: Vec<&str> = papers.iter().map(|p| p.label.as_str()).collect();
    // Both sizes named Custom are listed, with their sizes; the repeat of the first size is left out,
    // and a shown name another form already has gets a number.
    assert_eq!(labels, ["Custom (4 x 6 in) 2", "Custom (5 x 11.81 in)", "Custom 500x1181", "Custom (4 x 6 in)"]);
    let mut keys: Vec<&str> = papers.iter().map(|p| p.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 4, "{keys:?}");
    assert!((papers[1].width - 360.0).abs() < 1e-9 && (papers[1].height - 850.32).abs() < 1e-9);
}

#[test]
fn an_explicit_paper_is_refused_when_the_print_path_cannot_apply_it() {
    let (mut app, jobs) = app();
    assert!(app.run("file.print", json!({"paper": "Letter"})).is_err());
    assert!(jobs.borrow().is_empty());

    let sent = SentPapers::default();
    app.services.print = Some(Box::new(KeywordPrint(sent.clone(), true)));
    assert!(app.run("file.print", json!({"paper": "Letter", "directPdf": true})).is_err());
    assert!(sent.borrow().is_empty());
}

#[test]
fn long_windows_paper_labels_keep_dimensions_and_collision_numbers() {
    let name = "é".repeat(128);
    let suffix = " (4 x 6 in)";
    let prefix: String = name.chars().take(128 - suffix.chars().count()).collect();
    let collision = format!("{prefix}{suffix}");
    let out = format!("{name}\t400\t600\n{name}\t500\t700\n{collision}\t300\t300\n");
    let papers = crate::print::windows_papers(&driver_sizes(&out));
    assert_eq!(papers.len(), 3);
    assert!(papers.iter().all(|p| p.label.chars().count() <= 128));
    assert!(papers[0].label.ends_with(" (4 x 6 in) 2"), "{:?}", papers[0]);
    assert!(papers[1].label.ends_with(" (5 x 7 in)"), "{:?}", papers[1]);
    assert_eq!(papers[2].label, collision);
    for (i, paper) in papers.iter().enumerate() {
        assert!(papers[i + 1..].iter().all(|p| p.label != paper.label));
    }
}

/// A print queue that puts each page on the paper as it is, as `lp` does.
struct UprightQueue(Jobs);

impl PrintService for UprightQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.0.clone()).print(job)
    }

    fn turns_landscape(&self) -> bool {
        false
    }
}

#[test]
fn print_saved_without_a_service_keeps_its_link_warning_notes() {
    let written = Written::default();
    let captured = written.clone();
    let services = Services {
        download: Some(Box::new(move |name, bytes| {
            captured.borrow_mut().push((name.into(), bytes.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let dir = vectorcraft_testkit::TempDir::new("print-saved-missing-link");
    let (source, saved) = linked_print_document(&mut app, &dir);
    std::fs::remove_file(source).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    let reply = app.run("file.print", json!({"settings": {"graphics": {"fonts": "none"}}})).unwrap();
    assert_eq!(reply["printed"], false);
    assert_eq!(pages(&written.borrow()[0].1), 1);
    assert!(app.ui.status.contains("linked image output as its preview"), "{}", app.ui.status);
    assert!(app.ui.status.contains("saved as a PDF"), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().unwrap();
    assert_eq!(&app.ui.status, status);
    assert!(notes.iter().any(|note| note.contains("linked image output as its preview")), "{notes:?}");
    assert!(notes.len() > 1, "{notes:?}");
}

#[test]
fn a_queue_that_makes_the_copies_gets_one_with_their_number() {
    for shared in [false, true] {
        let sent = Copies::default();
        let services = Services { print: Some(Box::new(CopyQueue { sent: sent.clone(), shared })), ..Default::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 120, "height": 90, "artboards": 3})).unwrap();
        for collate in [true, false] {
            let r = app.run("file.print", json!({"settings": {"copies": 148, "collate": collate}})).unwrap();
            assert_eq!((r["pages"].clone(), r["copies"].clone(), r["collate"].clone()), (json!(444), json!(148), json!(collate)));
            crate::background::wait_all(&mut app);
        }
        // The printer's own PDF interpreter gets every copy in the PDF.
        app.run("file.print", json!({"settings": {"copies": 2, "collate": false}, "directPdf": true})).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(*sent.lock().unwrap(), [(148, true, 3), (148, false, 3), (1, true, 6)], "shared: {shared}");
        // A saved file holds every copy.
        let written: Written = Rc::default();
        let w = written.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        }));
        app.run("file.print", json!({"path": "/tmp/job.pdf", "settings": {"copies": 2}})).unwrap();
        assert_eq!(pages(&written.borrow()[0].1), 6);
    }
}

/// How each job sent to [`ColorQueue`] writes its CMYK colors: "tagged", "device" or "srgb".
type JobColors = Rc<RefCell<Vec<&'static str>>>;

/// A print queue that draws the pages in RGB when `rgb` is set.
struct ColorQueue {
    sent: JobColors,
    rgb: bool,
}

impl PrintService for ColorQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        let mut fills = vec![];
        vectorcraft_pdf::import(job.pdf).unwrap().walk(|n| {
            if let Some(Paint::Solid { color, .. }) = n.appearance.fill().map(|f| &f.paint) {
                fills.push(*color);
            }
        });
        assert!(!fills.is_empty(), "the job prints the art");
        let tagged = String::from_utf8_lossy(job.pdf).contains("/ICCBased");
        self.sent.borrow_mut().push(if fills.iter().all(|c| matches!(c, Color::Cmyk { .. })) {
            if tagged { "tagged" } else { "device" }
        } else {
            assert!(fills.iter().all(|c| matches!(c, Color::Rgb { .. })), "{fills:?}");
            "srgb"
        });
        Ok("Sent".into())
    }

    fn draws_in_srgb(&self) -> bool {
        self.rgb
    }

    fn scripts_may_print(&self) -> bool {
        true
    }
}

#[test]
fn each_print_route_gets_a_cmyk_documents_colors_in_the_form_it_draws() {
    for (rgb, drawn) in [(false, "tagged"), (true, "srgb")] {
        let sent = JobColors::default();
        let services = Services { print: Some(Box::new(ColorQueue { sent: sent.clone(), rgb })), ..Default::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 120, "height": 90, "colorMode": "cmyk"})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": {"c": 29, "m": 100, "y": 98, "k": 40}})).unwrap();
        assert_eq!(crate::print::script_printers(&mut app).unwrap().draws_in_srgb, rgb);
        // The printer's own PDF interpreter gets the ink numbers, and colors that are asked for win.
        // A request without params opens the dialog, so the first job names the printer.
        for p in [json!({"printer": "Office"}), json!({"directPdf": true}), json!({"documentColors": "device"})] {
            app.run("file.print", p).unwrap();
            crate::background::wait_all(&mut app);
        }
        assert_eq!(*sent.borrow(), [drawn, "device", "device"], "draws in RGB: {rgb}");
    }
}

#[test]
fn a_landscape_job_goes_upright_to_a_queue_that_does_not_turn_it() {
    let sizes = |pdf: &[u8]| vectorcraft_pdf::info(pdf, None).unwrap().pages.iter().map(|p| (p.width, p.height)).collect::<Vec<_>>();
    let landscape = json!({"settings": {"autoRotate": false, "orientation": "landscape", "artboards": "range", "range": "1"}});
    // The desktop's queue: Letter upright, the art turned on it.
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(UprightQueue(jobs.clone()))), ..Default::default() };
    let mut desktop = VectorcraftApp::new(Session::new(), services);
    desktop.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    desktop.run("file.print", landscape.clone()).unwrap();
    assert_eq!(sizes(&jobs.borrow()[0].2), [(612.0, 792.0)]);
    // A service that turns pages itself (the browser's dialog) gets the landscape page.
    let (mut app, jobs) = app();
    app.run("file.print", landscape).unwrap();
    assert_eq!(sizes(&jobs.borrow()[0].2), [(792.0, 612.0)]);
}

#[test]
fn driver_options_do_not_select_an_arbitrary_printer_if_the_default_is_missing() {
    let (mut app, jobs) = driver_app();
    app.services.print = Some(Box::new(DriverOptions { jobs: jobs.clone(), default_proofer: false, pending: Rc::default() }));
    let listed = app.run("print.printerOptions", json!({})).unwrap();
    assert_eq!(listed["printer"], Value::Null);
    let err = app.run("file.print", json!({"printerOptions": {"MediaType": "Glossy"}})).unwrap_err();
    assert!(err.contains("Choose a printer"), "{err}");
    assert!(jobs.borrow().is_empty(), "no job goes to the first listed queue");
    let receipt = app.run("file.print", json!({"printerOptions": {"MediaType": ""}})).unwrap();
    assert_eq!(receipt["printer"], Value::Null);
    assert_eq!(&*jobs.borrow(), &[(None, vec![])]);
}

#[test]
fn automation_lists_sends_checks_and_keeps_printer_options() {
    let (mut app, jobs) = driver_app();
    let listed = app.run("print.printerOptions", json!({"printer": "Office"})).unwrap();
    let keys: Vec<&str> = listed["options"].as_array().unwrap().iter().filter_map(|o| o["key"].as_str()).collect();
    assert_eq!(keys, ["InputSlot", "MediaType"]);
    assert_eq!(app.run("print.printerOptions", json!({})).unwrap()["printer"], "Proofer", "the default printer");
    // Sent with the job, from the parameter or the settings.
    let r = app
        .run(
            "file.print",
            json!({"printer": "Office", "printerOptions": {"InputSlot": "Tray2"}, "settings": {"printerOptions": {"MediaType": "Glossy"}}}),
        )
        .unwrap();
    assert_eq!(r["printerOptions"], json!({"InputSlot": "Tray2", "MediaType": "Glossy"}));
    let sent = jobs.borrow()[0].1.clone();
    assert_eq!(sent.len(), 2, "{sent:?}");
    // A choice the printer doesn't have is refused, naming the ones it has; nothing is sent.
    let e = app.run("file.print", json!({"printer": "Office", "printerOptions": {"InputSlot": "Tray9"}})).unwrap_err();
    assert!(e.contains("Tray9") && e.contains("Tray2"), "{e}");
    assert_eq!(jobs.borrow().len(), 1);
    // An option the printer doesn't offer is left out and named.
    let r = app.run("file.print", json!({"printer": "Proofer", "printerOptions": {"InputSlot": "Tray2", "MediaType": "Matte"}})).unwrap();
    assert_eq!(r["ignoredPrinterOptions"], json!(["InputSlot"]));
    assert_eq!(jobs.borrow()[1].1, [("MediaType".to_string(), "Matte".to_string())]);
    assert!(app.ui.status.contains("InputSlot"), "{}", app.ui.status);
    // An empty choice leaves the option to the printer: one it doesn't offer isn't named as left out.
    let r = app.run("file.print", json!({"printer": "Proofer", "printerOptions": {"InputSlot": "", "MediaType": "Matte"}})).unwrap();
    assert!(r.get("ignoredPrinterOptions").is_none(), "{r}");
    assert_eq!(jobs.borrow()[2].1, [("MediaType".to_string(), "Matte".to_string())]);
    // Settings given as null are absent, as a missing settings object is.
    app.run("file.print", json!({"printer": "Office", "settings": null, "printerOptions": {"InputSlot": "Tray2"}})).unwrap();
    assert_eq!(jobs.borrow()[3].1, [("InputSlot".to_string(), "Tray2".to_string())]);
    // A preset keeps them.
    app.run("print.presets.save", json!({"name": "Labels", "settings": {"printerOptions": {"InputSlot": "Tray2"}}})).unwrap();
    app.run("file.print", json!({"printer": "Office", "preset": "Labels"})).unwrap();
    assert_eq!(jobs.borrow()[4].1, [("InputSlot".to_string(), "Tray2".to_string())]);
    // Settings whose printerOptions isn't an object are refused, not replaced or crashed on.
    for settings in [json!({"printerOptions": "invalid"}), json!("invalid")] {
        let e = app.run("file.print", json!({"printer": "Office", "settings": settings, "printerOptions": {"InputSlot": "Tray2"}})).unwrap_err();
        assert!(e.contains("must be an object"), "{e}");
    }
    assert_eq!(jobs.borrow().len(), 5, "nothing more was sent");
    // Without a printer, the job goes to the default printer the options were checked for.
    let r = app.run("file.print", json!({"printerOptions": {"MediaType": "Matte"}})).unwrap();
    assert_eq!(r["printer"], "Proofer");
    assert_eq!(jobs.borrow()[5].0.as_deref(), Some("Proofer"));
    // A keyword the spooler would read as more than one option is refused.
    assert!(app.run("print.setup", json!({"settings": {"printerOptions": {"InputSlot=Tray2 -o x": "y"}}})).is_err());
}

#[test]
fn print_past_max_pages_neither_prints_nor_saves() {
    // Three artboards × 2 copies is 6 pages: a limit of 5 sends no job.
    let (mut app, jobs) = app();
    let r = app.run("file.print", json!({"settings": {"copies": 2}, "maxPages": 5})).unwrap();
    assert_eq!(r, json!({"pages": 6, "format": "pdf"}));
    assert!(jobs.borrow().is_empty(), "nothing is sent");
    // Within the limit the job prints as before.
    let r = app.run("file.print", json!({"settings": {"copies": 2}, "maxPages": 6})).unwrap();
    assert_eq!((r["pages"].clone(), r["printed"].clone()), (json!(6), json!(true)));
    assert_eq!(jobs.borrow().len(), 1);
    // Saved to a path, a job past the limit writes nothing.
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let r = app.run("file.print", json!({"path": "/tmp/job.pdf", "settings": {"copies": 2}, "maxPages": 5})).unwrap();
    assert_eq!(r, json!({"pages": 6, "format": "pdf"}));
    assert!(written.borrow().is_empty(), "nothing is written");
    // A null limit is an error, not "no limit".
    assert!(app.run("file.print", json!({"maxPages": null})).is_err());
    assert_eq!(jobs.borrow().len(), 1, "nothing more is sent");
}
