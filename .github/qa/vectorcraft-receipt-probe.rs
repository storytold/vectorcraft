use vectorcraft_ui_egui::print::{PrintJob, PrintService};

pub fn run() -> std::process::ExitCode {
    match simulate() {
        Ok(report) => {
            println!("{report}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn simulate() -> Result<serde_json::Value, String> {
    let mut args = std::env::args_os().skip(2);
    let mode = args.next().ok_or("missing test mode")?;
    let pdf = std::fs::read(args.next().ok_or("missing test PDF path")?).map_err(|error| error.to_string())?;
    let mut service = super::printing::SystemPrint::default();
    let job = PrintJob { printer: None, title: "VectorCraft receipt probe", pdf: &pdf, paper: Some("QA.NamedForm"), direct_pdf: false };
    let result = if mode == "shared" { service.shared_print().ok_or("missing desktop printing closure")?(&job) } else { service.print(&job) };
    Ok(serde_json::json!({ "parent": std::process::id(), "result": result }))
}
