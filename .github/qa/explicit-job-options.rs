use std::{env, fs, path::PathBuf};

use serde_json::json;
use vectorcraft_engine::script::printing::{JobOptions, OutputColor, Sides};
use vectorcraft_ui_egui::print::{PrintJob, PrintService};

pub(crate) fn run() {
    assert_eq!(env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
    let queue = env::var("VECTORCRAFT_CAPTURE_QUEUE").unwrap();
    assert!(queue.starts_with("Craft QA options "));
    let case = env::var("VECTORCRAFT_CAPTURE_CASE").unwrap();
    let grayscale = match case.as_str() {
        "monochrome" => true,
        "color" => false,
        _ => panic!("unknown capture case"),
    };
    let two_sided = craft::print::two_sided(&queue) == Some(true);
    let sides = if grayscale && two_sided { Sides::LongEdge } else { Sides::OneSided };

    let folder = PathBuf::from(env::var_os("VECTORCRAFT_CAPTURE_REPORT").unwrap());
    let path = folder.join(format!("{case}-composed.pdf"));
    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &json!({ "width": 160, "height": 120 })).unwrap();
    session.execute("artboard.new", &json!({ "x": 200, "y": 0, "width": 160, "height": 120 })).unwrap();
    for (x, color) in [(12, "#2044d0"), (230, "#d82420")] {
        session.execute("shape.rectangle", &json!({ "x": x, "y": 22, "width": 45, "height": 36 })).unwrap();
        session.execute("paint.setFill", &json!({ "color": color, "opacity": 60 })).unwrap();
        session.execute("paint.setStroke", &json!({ "none": true })).unwrap();
    }
    let report = session.execute("file.print", &json!({ "path": path, "settings": { "color": { "grayscale": grayscale } } })).unwrap();
    assert_eq!(report["pages"], 2);
    let grayscale_composed = report["compositeGrayscale"] == true;
    assert_eq!(grayscale_composed, grayscale);
    let pdf = fs::read(&path).unwrap();
    let job = PrintJob {
        printer: Some(&queue),
        title: "VectorCraft QA explicit job options",
        pdf: &pdf,
        paper: None,
        direct_pdf: false,
        driver_settings: None,
        options: JobOptions { color: Some(if grayscale { OutputColor::Monochrome } else { OutputColor::Color }), duplex: Some(sides) },
        grayscale_composed,
    };
    let service = crate::printing::SystemPrint::default();
    let result = service.shared_print().unwrap()(&job);
    let (outcome, message) = match result {
        Ok(note) => ("submitted", note),
        Err(error) if grayscale && error.contains("did not retain the requested grayscale") => ("refused", error),
        Err(error) => panic!("unexpected native error: {error}"),
    };
    fs::write(
        folder.join(format!("{case}.json")),
        serde_json::to_string_pretty(&json!({
            "outcome": outcome, "message": message,
            "duplexAdvertised": two_sided, "duplexRequested": format!("{sides:?}"), "grayscaleComposed": grayscale_composed
        }))
        .unwrap(),
    )
    .unwrap();
}
