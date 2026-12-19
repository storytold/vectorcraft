//! Select a built font and show the result of its binary preflight.

use craft::host::{PickRequest, Picked};
use craft::ui::dialog::{Alert, HostedAlert};
use serde_json::Value;

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

const FORMATS: &[&str] = &["ttf", "otf", "woff", "woff2"];

pub(crate) fn command(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if params.is_null() || params.as_object().is_some_and(|fields| fields.is_empty()) {
        return pick(app, None);
    }
    if params.as_object().is_some_and(|fields| fields.len() == 1 && fields.contains_key("compareDrawing")) {
        return pick(app, params.get("compareDrawing").cloned());
    }
    check(app, params.clone())
}

fn pick(app: &mut VectorcraftApp, comparison: Option<Value>) -> Result<Value, String> {
    let compares = match comparison.as_ref() {
        None | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true) | Value::Object(_)) => true,
        _ => return Err(tl!("Choose saved or draft font settings for the comparison.").into()),
    };
    let drawing = if compares {
        let doc = app.session.active().ok_or_else(|| tl!("Open the drawing to compare first.").to_string())?;
        Some((doc.uid, doc.revision))
    } else {
        None
    };
    let owner = if compares { Owner::Document } else { Owner::Free };
    let request = PickRequest::open("font-preflight").filter(tl!("Font Files"), FORMATS);
    let pending =
        file_asks::ask_reading_at_most(app, request, vectorcraft_engine::cmd::fontfiles::MAX_FONT_FILE as usize, owner, move |app, picked| {
            if let Picked::Failed(error) = picked {
                return Err(error);
            }
            let Some(mut params) = file_asks::open_params(&picked) else { return Ok(Value::Null) };
            if let Some(drawing) = drawing
                && app.session.active().map(|doc| (doc.uid, doc.revision)) != Some(drawing)
            {
                return Err(tl!("The drawing changed. Choose the font file again to compare it.").into());
            }
            if let Some(comparison) = comparison {
                params.insert("compareDrawing".into(), comparison);
            }
            check(app, Value::Object(params))
        });
    Ok(pending)
}

fn check(app: &mut VectorcraftApp, params: Value) -> Result<Value, String> {
    let report = app.run("text.preflightFont", params)?;
    let (title, message, details) = message(&report)?;
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            let mut alert = Alert::new(title, message);
            if !details.is_empty() {
                alert = alert.details(tl!("Details"), details);
            }
            host.open(HostedAlert::new(alert));
        });
    }
    Ok(report)
}

fn message(report: &Value) -> Result<(String, String, String), String> {
    let name = report["name"].as_str().unwrap_or_default();
    let incomplete = || tl!("The font report is incomplete.").to_string();
    let mut details = Vec::new();
    let (title, detail) = if report["valid"] == true {
        let format = report["format"].as_str().ok_or_else(incomplete)?.to_ascii_uppercase();
        let glyphs = report["glyphs"].as_u64().ok_or_else(incomplete)?;
        let tables = report["tables"].as_u64().ok_or_else(incomplete)?;
        let mapped = report["mappedCharacters"].as_u64().ok_or_else(incomplete)?;
        let units = report["unitsPerEm"].as_u64().ok_or_else(incomplete)?;
        let value = |key| report[key].as_str().unwrap_or(tl!("Missing"));
        let features = report["layoutFeatures"].as_array().ok_or_else(incomplete)?;
        let mut summary = format!(
            "{format}\n{} {glyphs}\n{} {tables}\n{} {mapped}\n{} {units}\n{} {}\n{} {}\n{} {}\n{} {}",
            tl!("Glyphs"),
            tl!("Tables"),
            tl!("Mapped characters"),
            tl!("Units per em"),
            tl!("Family"),
            value("family"),
            tl!("Style"),
            value("style"),
            tl!("PostScript name"),
            value("postscriptName"),
            tl!("Layout features"),
            features.len(),
        );
        if !features.is_empty() {
            let tags = features.iter().filter_map(Value::as_str).take(32).collect::<Vec<_>>().join(", ");
            details.push(format!("{} {tags}", tl!("Layout feature tags:")));
            if features.len() > 32 {
                details.push(format!("{} {}", tl!("Additional layout feature tags not shown:"), features.len() - 32));
            }
        }
        let warnings = report["warnings"].as_array().ok_or_else(incomplete)?;
        details.extend(warnings.iter().filter_map(Value::as_str).map(str::to_owned));
        let mut attention = !warnings.is_empty();
        if let Some(comparison) = report.get("comparison") {
            let status = comparison["status"].as_str().ok_or_else(incomplete)?;
            let summary_line = match status {
                "matches" => tl!("Matches the drawing's checked font properties."),
                "different" => tl!("Font properties differ from the drawing."),
                "incomplete" => tl!("The drawing comparison is incomplete."),
                "unavailable" => tl!("The drawing could not be compared."),
                _ => return Err(incomplete()),
            };
            summary.push_str(&format!("\n\n{summary_line}"));
            if let Some(count) = comparison["differences"].as_u64() {
                summary.push_str(&format!("\n{} {count}", tl!("Differences")));
            }
            if let Some(problem) = comparison["problem"].as_str() {
                details.push(problem.to_owned());
            }
            if let Some(findings) = comparison["findings"].as_array() {
                details.extend(findings.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            attention |= status != "matches";
        }
        (if attention { tl!("Font file needs attention") } else { tl!("Font file passed preflight") }, summary)
    } else {
        let problem = report["problem"].as_str().ok_or_else(incomplete)?;
        (tl!("Font file needs attention"), problem.to_string())
    };
    let body = if name.is_empty() { detail } else { format!("{name}\n\n{detail}") };
    Ok((title.to_string(), body, details.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn comparison_warnings_show_actionable_details() {
        let report = json!({"name":"Example.woff2", "valid":true, "format":"woff2", "glyphs":3, "tables":10,
            "family":"Example", "style":"Regular", "postscriptName":"Example-Regular", "unitsPerEm":1000,
            "mappedCharacters":2, "layoutFeatures":["kern"], "warnings":[],
            "comparison":{"status":"different", "differences":1, "findings":["U+0041 horizontal advance: drawing 600, file 640"]}});
        let (title, summary, details) = message(&report).unwrap();
        assert_eq!(title, "Font file needs attention");
        assert!(summary.contains("Example.woff2") && summary.contains("Differences 1"));
        assert!(details.contains("kern") && details.contains("U+0041 horizontal advance"));
    }

    #[test]
    fn long_layout_feature_lists_report_how_many_tags_are_omitted() {
        let report = json!({"name":"Example.ttf", "valid":true, "format":"ttf", "glyphs":3, "tables":10,
            "family":"Example", "style":"Regular", "postscriptName":"Example-Regular", "unitsPerEm":1000,
            "mappedCharacters":2, "layoutFeatures": (0..40).map(|i| format!("t{i:03}")).collect::<Vec<_>>(), "warnings":[]});
        let (_, summary, details) = message(&report).unwrap();
        assert!(summary.contains("Layout features 40"));
        assert!(details.contains("t031") && !details.contains("t032"));
        assert!(details.contains("Additional layout feature tags not shown: 8"));
    }
}
