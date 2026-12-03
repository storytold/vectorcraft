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

    let directory = tempfile::tempdir().unwrap();
    let svg = directory.path().join("transparent-print.svg");
    let generated = directory.path().join("composed-print.pdf");
    fs::write(
        &svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="120" viewBox="0 0 160 120">
          <rect x="10" y="12" width="45" height="31" fill="#2044d0"/>
          <rect x="70" y="48" width="52" height="42" fill="#d82420" opacity=".6"/>
          <rect x="119" y="94" width="10" height="9" fill="#278340"/>
        </svg>"##,
    )
    .unwrap();
    let mut session = vectorcraft_engine::Session::new();
    session.execute("document.open", &json!({ "path": svg })).unwrap();
    let report = session.execute("file.print", &json!({ "path": generated, "forPrinter": true })).unwrap();
    assert_eq!(report["pages"], 1);
    let source = fs::read(&generated).unwrap();
    let flattened = super::legacy_spool_copy::flatten(&source, false).expect("the real VectorCraft sheet is eligible");
    assert!(flattened.every_sheet);
    assert_ne!(source, flattened.pdf);

    let case = env::var("VECTORCRAFT_CAPTURE_CASE").unwrap();
    let evidence = PathBuf::from(env::var_os("VECTORCRAFT_CAPTURE_REPORT").unwrap());
    fs::write(evidence.join(format!("{case}-composed.pdf")), &source).unwrap();
    if !xps.unwrap() {
        fs::write(evidence.join(format!("{case}-prepared.pdf")), &flattened.pdf).unwrap();
    }
    let job = PrintJob { printer: Some(&queue), title: "VectorCraft QA color", pdf: &source, paper: Some("Letter"), direct_pdf: false };
    match case.as_str() {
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
