//! Export Selection (`document.exportSelection` without params): the picked format's options
//! dialog follows the save panel, as in Export As, and writes the selection alone.

use serde_json::json;

use super::tests_export::{Written, answer_saves, app_saving, confirm, frame, kind, names, on_save};

include!("../tests/support/dialogs/tests_export_selection.rs");

/// Every format with an options dialog shows it after the save panel, writes nothing before its OK, and OK
/// writes the selection alone, cropped to the selected 10×5 pt rectangle: the PDF's page, the PNG at 72 ppi,
/// the SVG's view box, the EPS bounding box and the DXF's extents.
#[test]
fn export_selection_continues_in_each_formats_options() {
    let (mut app, written) = app_saving(2, |_| String::new());
    app.run("shape.rectangle", json!({"x": 40, "y": 30, "width": 10, "height": 5})).unwrap();
    for (ext, options) in [("pdf", "pdf-export"), ("svg", "svgOptions"), ("png", "pngOptions"), ("eps", "epsOptions"), ("dxf", "dxfOptions")] {
        let path = format!("/out/sel.{ext}");
        let before = names(&written).len();
        picking(&path);
        app.run("document.exportSelection", json!({})).unwrap();
        answer_saves(&mut app);
        assert_eq!(kind(&app).as_deref(), Some(options), "{ext}");
        assert_eq!(names(&written).len(), before, "{ext}: nothing is written before OK");
        frame(&mut app);
        confirm(&mut app);
        assert!(kind(&app).is_none(), "{ext}");
        assert_eq!(names(&written).last(), Some(&path), "{ext}");
        let text = last_text(&written);
        match ext {
            "pdf" => {
                let pdf = vectorcraft_pdf::import(&written.borrow().last().unwrap().1).unwrap();
                assert_eq!(pdf.artboards.len(), 1, "{ext}");
                let page = pdf.artboards[0].rect;
                assert_eq!((page.width().round(), page.height().round()), (10.0, 5.0), "the selection's crop, not the art's bounds");
            }
            "png" => assert_eq!(png_size(&written.borrow().last().unwrap().1), (10, 5), "10×5 pt at 72 ppi"),
            "svg" => assert!(text.contains(r#"viewBox="0 0 10 5""#), "{text}"),
            "eps" => assert!(text.contains("%%BoundingBox: 0 0 10 5"), "{text}"),
            _ => {
                let at = text.find("$EXTMAX").unwrap_or_else(|| panic!("no extents: {text}"));
                let max: Vec<f64> = text[at..].lines().skip(1).collect::<Vec<_>>().chunks(2).take(2).map(|c| c[1].trim().parse().unwrap()).collect();
                // In millimeters, DXF Options' default unit: 10×5 pt.
                assert!((max[0] - 10.0 * 25.4 / 72.0).abs() < 1e-3 && (max[1] - 5.0 * 25.4 / 72.0).abs() < 1e-3, "the selection's extents: {max:?}");
            }
        }
    }
    assert_eq!(names(&written).len(), 5, "one file each");
    assert!(app.ui.dxf_options.get(crate::io::EXPORT_SELECTION).is_none(), "Export Selection is no remembered DXF option");
    assert!(app.ui.eps_options.get(crate::io::EXPORT_SELECTION).is_none(), "Export Selection is no remembered EPS option");
}
