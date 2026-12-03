use std::{env, fs, path::PathBuf};

use serde_json::json;
use vectorcraft_engine::script::printing::{JobOptions, Sides};
use vectorcraft_ui_egui::print::{PrintJob, PrintService};

pub(crate) fn run() {
    assert_eq!(env::var("RUNNER_ENVIRONMENT").as_deref(), Ok("github-hosted"));
    let queue = env::var("VECTORCRAFT_CAPTURE_QUEUE").unwrap();
    assert!(queue.starts_with("Craft QA duplex A4 "));
    let case = env::var("VECTORCRAFT_CAPTURE_CASE").unwrap();
    let sides = match case.as_str() {
        "simplex" => Sides::OneSided,
        "long-edge" => Sides::LongEdge,
        "short-edge" => Sides::ShortEdge,
        _ => panic!("unknown duplex capture case"),
    };

    let folder = PathBuf::from(env::var_os("VECTORCRAFT_CAPTURE_REPORT").unwrap());
    let path = folder.join(format!("{case}-composed.pdf"));
    let mut session = vectorcraft_engine::Session::new();
    session.execute("file.new", &json!({ "width": 180, "height": 120 })).unwrap();
    session.execute("artboard.new", &json!({ "x": 240, "y": 0, "width": 180, "height": 120 })).unwrap();
    for (x, y, width, height) in [(12, 14, 28, 24), (335, 48, 65, 50)] {
        session.execute("shape.rectangle", &json!({ "x": x, "y": y, "width": width, "height": height })).unwrap();
        session.execute("paint.setFill", &json!({ "color": "#121212", "opacity": 80 })).unwrap();
        session.execute("paint.setStroke", &json!({ "none": true })).unwrap();
    }
    let report = session
        .execute("file.print", &json!({ "path": path, "settings": { "media": "a4", "autoRotate": false, "orientation": "portrait" } }))
        .unwrap();
    assert_eq!(report["pages"], 2);
    let pdf = fs::read(&path).unwrap();
    let job = PrintJob {
        printer: Some(&queue),
        title: "VectorCraft QA duplex artboards",
        pdf: &pdf,
        paper: None,
        direct_pdf: false,
        driver_settings: None,
        options: JobOptions { color: None, duplex: Some(sides) },
        grayscale_composed: false,
    };
    let service = crate::printing::SystemPrint::default();
    let result = service.shared_print().unwrap()(&job);
    let (outcome, message) = match result {
        Ok(note) => ("submitted", note),
        Err(error) if error.contains("nothing was sent") => ("refused", error),
        Err(error) => ("error", error),
    };
    fs::write(
        folder.join(format!("{case}.json")),
        serde_json::to_string_pretty(&json!({
            "outcome": outcome, "message": message,
            "sharedDuplexAdvertised": craft::print::two_sided(&queue),
            "duplexRequested": format!("{sides:?}")
        }))
        .unwrap(),
    )
    .unwrap();
}
