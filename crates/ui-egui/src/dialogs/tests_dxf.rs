//! Export As → DXF Options and DWG Options, drawn headlessly.

use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;

use super::tests_export::{app, confirm, frame, names, set, try_confirm};
use super::tests_raster_formats::fields;

include!("../tests/support/dialogs/tests_dxf.rs");

/// Binary DXF is off at first, stays through a preset, writes a binary file and is remembered.
#[test]
fn binary_dxf_writes_a_binary_file_and_stays_through_a_preset() {
    let is_binary = |bytes: &[u8]| bytes.starts_with(vectorcraft_cad::import::BINARY_SENTINEL);
    let (mut app, written) = app(1);
    app.run("ui.dxfOptionsDialog", json!({"path": "/out/a.dxf"})).unwrap();
    frame(&mut app);
    assert_eq!(fields(&app).bool("binary"), Some(false), "off by default");
    confirm(&mut app);
    assert!(!is_binary(&written.borrow()[0].1));
    app.run("ui.dxfOptionsDialog", json!({"path": "/out/b.dxf"})).unwrap();
    set(&mut app, "binary", json!(true));
    set(&mut app, "dxfPreset", json!("cnc"));
    frame(&mut app);
    assert_eq!((show(&fields(&app), "dxfPreset"), fields(&app).bool("binary")), ("cnc".into(), Some(true)));
    confirm(&mut app);
    assert!(is_binary(&written.borrow()[1].1));
    crate::menus::invoke(&mut app, "ui.dxfOptionsDialog", json!({}));
    assert_eq!(fields(&app).bool("binary"), Some(true), "remembered for the next export");
}

/// An Export Selection flag that is not true or false is refused, and is not remembered: the next
/// export writes.
#[test]
fn a_bad_export_selection_flag_is_refused_and_not_remembered() {
    let (mut app, written) = app(1);
    app.run("ui.dxfOptionsDialog", json!({"path": "/out/a.dxf", "exportSelection": "false"})).unwrap();
    frame(&mut app);
    assert!(try_confirm(&mut app).is_err());
    assert!(written.borrow().is_empty());
    assert!(app.ui.dxf_options.get(crate::io::EXPORT_SELECTION).is_none(), "{}", app.ui.dxf_options);
    app.run("ui.dxfOptionsDialog", json!({"path": "/out/b.dxf"})).unwrap();
    frame(&mut app);
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/b.dxf"]);
}
