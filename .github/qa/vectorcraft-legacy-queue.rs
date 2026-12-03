#[test]
#[ignore = "requires an isolated file-port fixture provisioned on the GitHub-hosted Windows runner"]
fn capture_legacy_queue_through_the_vectorcraft_print_service() {
    use std::{env, fs, path::PathBuf};

    use serde_json::json;
    use vectorcraft_ui_egui::print::{PrintJob, PrintService};

    assert_eq!(env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
    let queue = env::var("VECTORCRAFT_CAPTURE_QUEUE").unwrap();
    assert!(queue.starts_with("Craft QA legacy "));
    let family = env::var("VECTORCRAFT_CAPTURE_DRIVER").unwrap();
    let xps = craft::print::xps_driver(&queue);
    assert_eq!(xps, Some(family == "ps-class"));

    let case = env::var("VECTORCRAFT_CAPTURE_CASE").unwrap();
    let (layout, implementation) = case.split_once('-').unwrap();
    let generated_dir = tempfile::tempdir().unwrap();
    let generated = generated_dir.path().join("composed-print.pdf");
    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &json!({ "width": 160, "height": 120 })).unwrap();
    for board in 0..4 {
        let origin = 200 * board;
        if board != 0 {
            session.execute("artboard.new", &json!({ "x": origin, "y": 0, "width": 160, "height": 120 })).unwrap();
        }
        session.execute("shape.rectangle", &json!({ "x": origin + 15 + 30 * board, "y": 15, "width": 16, "height": 28 })).unwrap();
        session.execute("paint.setFill", &json!({ "color": "#2044d0", "opacity": 100 })).unwrap();
        session.execute("paint.setStroke", &json!({ "none": true })).unwrap();
        if board % 2 == 1 {
            session.execute("shape.rectangle", &json!({ "x": origin + 78, "y": 80, "width": 51, "height": 24 })).unwrap();
            session.execute("paint.setFill", &json!({ "color": "#d82420", "opacity": 60 })).unwrap();
            session.execute("paint.setStroke", &json!({ "none": true })).unwrap();
        }
    }
    let ranged = layout == "range";
    let settings = if ranged {
        json!({ "artboards": "range", "range": "2,4", "reverse": true, "autoRotate": false })
    } else {
        json!({ "artboards": "all", "autoRotate": false })
    };
    let report = session.execute("file.print", &json!({ "path": generated, "forPrinter": true, "settings": settings })).unwrap();
    assert_eq!(report["pages"], if ranged { 2 } else { 4 });
    let source = fs::read(&generated).unwrap();
    let flattened = super::legacy_spool_copy::flatten(&source, false).expect("the real VectorCraft sheet is eligible");
    assert_eq!(flattened.every_sheet, ranged);
    assert_ne!(source, flattened.pdf);

    let evidence = PathBuf::from(env::var_os("VECTORCRAFT_CAPTURE_REPORT").unwrap());
    fs::write(evidence.join(format!("{case}-composed.pdf")), &source).unwrap();
    if !xps.unwrap() {
        fs::write(evidence.join(format!("{case}-prepared.pdf")), &flattened.pdf).unwrap();
    }
    let job = PrintJob { printer: Some(&queue), title: "VectorCraft QA color", pdf: &source, paper: Some("Letter"), direct_pdf: false };
    match implementation {
        "baseline" => {
            let settings = super::system::settings(&job);
            assert_eq!(settings.copies, 1);
            craft::print::submit(job.pdf, &settings).unwrap();
        }
        "candidate" => {
            super::SystemPrint::default().print(&job).unwrap();
        }
        _ => panic!("unknown capture case"),
    }
}
