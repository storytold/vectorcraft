//! Select a built font and show the result of its binary preflight.

use craft::host::PickRequest;
use craft::ui::dialog::{Alert, HostedAlert};
use serde_json::Value;

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

const FORMATS: &[&str] = &["ttf", "otf", "woff", "woff2"];

pub(crate) fn command(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if !params.is_null() && !params.as_object().is_some_and(|fields| fields.is_empty()) {
        return check(app, params.clone());
    }
    let request = PickRequest::open("font-preflight").filter(tl!("Font Files"), FORMATS);
    Ok(file_asks::ask(app, request, Owner::Free, |app, picked| match file_asks::open_params(&picked) {
        Some(params) => check(app, Value::Object(params)),
        None => Ok(Value::Null),
    }))
}

fn check(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    let report = app.run("text.preflightFont", params)?;
    let (title, message) = message(&report)?;
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            host.open(HostedAlert::new(Alert::new(title, message)));
        });
    }
    Ok(report)
}

fn message(report: &Value) -> Result<(String, String), String> {
    let name = report["name"].as_str().unwrap_or_default();
    let incomplete = || tl!("The font report is incomplete.").to_string();
    let (title, detail) = if report["valid"] == true {
        let format = report["format"].as_str().ok_or_else(incomplete)?.to_ascii_uppercase();
        let glyphs = report["glyphs"].as_u64().ok_or_else(incomplete)?;
        let tables = report["tables"].as_u64().ok_or_else(incomplete)?;
        (tl!("Font file passed preflight"), format!("{format}\n{} {glyphs}\n{} {tables}", tl!("Glyphs"), tl!("Tables")))
    } else {
        let problem = report["problem"].as_str().ok_or_else(incomplete)?;
        (tl!("Font file needs attention"), problem.to_string())
    };
    let body = if name.is_empty() { detail } else { format!("{name}\n\n{detail}") };
    Ok((title.to_string(), body))
}
