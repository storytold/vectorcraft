//! Live Vector Bevel effect (`stylize.vectorBevel`): parameter validation and SVG/PDF vector export.

use serde_json::json;
use vectorcraft_color::Paint;
use vectorcraft_doc::NodeKind;

use crate::tests_adjust::session;

#[test]
fn vector_bevel_rejects_unknown_profile_direction_and_join() {
    let mut s = session();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();

    // Unknown profile, direction, and join are refused on effect.apply.
    let err = s.execute("effect.apply", &json!({"effect": "stylize.vectorBevel", "params": {"profile": "chiselled"}})).unwrap_err();
    assert!(err.to_string().contains("profile"), "{err}");
    let err = s.execute("effect.apply", &json!({"effect": "stylize.vectorBevel", "params": {"direction": "sideways"}})).unwrap_err();
    assert!(err.to_string().contains("direction"), "{err}");
    let err = s.execute("effect.apply", &json!({"effect": "stylize.vectorBevel", "params": {"join": "sharp"}})).unwrap_err();
    assert!(err.to_string().contains("join"), "{err}");

    // Omitted params take defaults, and canonical `chiseled` / `chiseled2` ids are accepted.
    s.execute("effect.apply", &json!({"effect": "stylize.vectorBevel"})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "params": {"profile": "chiseled", "direction": "outside", "join": "round"}})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "params": {"profile": "chiseled2", "direction": "inside", "join": "bevel"}})).unwrap();

    // Unknown values are refused on effect.setParams too.
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"profile": "nope"}})).unwrap_err();
    assert!(err.to_string().contains("profile"), "{err}");
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"direction": "middle"}})).unwrap_err();
    assert!(err.to_string().contains("direction"), "{err}");
    let err = s.execute("effect.setParams", &json!({"index": 0, "params": {"join": "square"}})).unwrap_err();
    assert!(err.to_string().contains("join"), "{err}");
}

#[test]
fn vector_bevel_exports_facets_as_vector_paths_in_svg_and_pdf() {
    let mut s = session();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#4488cc", "ids": [id]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.vectorBevel", "params": {"profile": "flat", "direction": "inside", "size": 16}})).unwrap();

    let count_painted_paths = |doc: &vectorcraft_doc::Document| -> (usize, usize) {
        let mut paths = 0usize;
        let mut colors = std::collections::BTreeSet::new();
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Path { clipping: false, .. })
                && let Paint::Solid { color, .. } = n.appearance.fill_paint()
            {
                paths += 1;
                let [r, g, b, _] = color.to_rgba8(1.0);
                colors.insert((r, g, b));
            }
        });
        (paths, colors.len())
    };

    // SVG export writes the beveled facets as shaded vector paths (no rasterization).
    let svg_doc = crate::cmd::links::svg_written_art(&s.doc().unwrap().doc, false, false).to_document();
    let svg = vectorcraft_svg::export(&svg_doc, &Default::default());
    assert!(!svg.contains("<image "), "beveled vector art must not rasterize in SVG");
    let imported_svg = vectorcraft_svg::import(&svg).unwrap();
    let (svg_paths, svg_colors) = count_painted_paths(&imported_svg);
    assert!(svg_paths >= 5, "SVG should contain beveled facets and cap as paths, got {svg_paths}");
    assert!(svg_colors >= 3, "SVG facets should carry distinct shaded colors, got {svg_colors}");

    // PDF export writes the beveled facets as shaded vector paths too.
    let pdf = crate::cmd::rasterfx::export_pdf(&s.doc().unwrap().doc, &Default::default()).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    let imported_pdf = vectorcraft_pdf::import(&pdf).unwrap();
    let (pdf_paths, pdf_colors) = count_painted_paths(&imported_pdf);
    assert!(pdf_paths >= 5, "PDF should contain beveled facets and cap as paths, got {pdf_paths}");
    assert!(pdf_colors >= 3, "PDF facets should carry distinct shaded colors, got {pdf_colors}");
}
