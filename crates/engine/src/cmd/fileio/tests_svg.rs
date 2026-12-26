//! SVG Options through the engine: every option changes the output, artboards write one file
//! each, junk is rejected, and Save writes SVG with remembered options.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_svg.rs");

/// Unreadable or changed editing data falls back to the current root's units.
#[test]
fn editing_svg_point_roots_fall_back_to_artwork() {
    let doc = vectorcraft_doc::Document::new(216.0, 144.0);
    let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, units: Some(vectorcraft_svg::SizeUnit::Pt), ..Default::default() };
    let native = vectorcraft_format::save(&doc, false);
    let intact = vectorcraft_svg::export_full(&doc, &opts, Some(&native)).svg;
    let damaged = vectorcraft_svg::export_full(&doc, &opts, Some(b"unreadable document")).svg;
    let stale = intact.replace(r#"width="216pt""#, r#"width="108pt""#);
    for (text, expected, warning) in [(damaged, "216pt", load::EDITING_DAMAGED), (stale, "108pt", load::EDITING_STALE)] {
        let mut s = Session::new();
        let r =
            s.execute("document.open", &json!({"name": "fallback.svg", "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap();
        assert_eq!(r["restored"], false, "{r}");
        assert!(r["warnings"].as_array().unwrap().contains(&json!(warning)), "{r}");
        let out = svg(&mut s, json!({}));
        assert!(out.contains(&format!(r#"width="{expected}""#)), "{out}");
    }
}
