//! Export As → EPS Options, drawn headlessly.

use craft::ui::patterns::form_dialogs::DialogFields;
use serde_json::json;

use super::tests_export::{app, cancel, confirm, frame, kind, set, try_set};
use super::tests_print::press;
use super::tests_raster_formats::fields;
use super::*;
use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_eps.rs");

/// A dialog's values as JSON, to compare two states.
fn as_json(d: &DialogFields) -> serde_json::Value {
    serde_json::to_value(d).unwrap_or_default()
}

#[test]
fn custom_flattener_options_start_from_the_preset_and_cancel_goes_back_unchanged() {
    let (mut app, _) = app(1);
    app.run("ui.epsOptionsDialog", json!({"path": "/out/a.eps", "flattenerPreset": "high"})).unwrap();
    frame(&mut app);
    let before = as_json(&fields(&app));
    open_custom(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(eps_options::CUSTOM_KIND));
    let d = fields(&app);
    assert_eq!(
        (d.number("balance"), d.number("lineArtPpi"), d.bool("clipComplexRegions")),
        (Some(100.0), Some(1200.0), Some(true)),
        "High Resolution's"
    );
    assert_ne!(d.bool("preserveAlpha"), Some(true), "EPS has no alpha");
    set(&mut app, "balance", json!(10));
    cancel(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("epsOptions"));
    assert_eq!(as_json(&fields(&app)), before, "Cancel leaves EPS Options as they were");
}

#[test]
fn bad_custom_flattener_options_keep_the_dialog_open() {
    let (mut app, _) = app(1);
    app.run("ui.epsOptionsDialog", json!({"path": "/out/a.eps", "overprints": "discard"})).unwrap();
    frame(&mut app);
    open_custom(&mut app);
    // A resolution out of range is refused as it is set (the framework's `FieldRefusal::Rejects`); the dialog stays.
    let e = try_set(&mut app, "gradientPpi", json!(9000)).unwrap_err();
    assert!(e.contains("gradientPpi"), "{e}");
    frame(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(eps_options::CUSTOM_KIND));
    // Overprints decides whether overprints are kept, so OK keeps the option as it was.
    set(&mut app, "gradientPpi", json!(150));
    // Its row is greyed out, so it refuses the change (pl.F4).
    assert!(try_set(&mut app, "preserveAlpha", json!(true)).is_err());
    confirm(&mut app);
    frame(&mut app);
    let custom = flattener(&fields(&app));
    assert_eq!((custom["preserveOverprints"].as_bool(), custom["preserveAlpha"].as_bool()), (Some(true), Some(false)));
}
