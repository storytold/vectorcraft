//! Export As → HP-GL, drawn headlessly: listed with the other formats, then HP-GL Options (version,
//! curve tolerance, origin, pens, path order), remembered for the next export, and one plot per
//! artboard with Use Artboards.

use craft::ui::patterns::form_dialogs::DialogFields;
use serde_json::json;
use vectorcraft_ui_egui::testing::steps::AppSteps;

// PLAN: assumed `fields(&app)` (values of the top hosted dialog) and `press(&mut app, name)` (the control channel's
// click on a control by name, export-w23) in export-w9's helpers.
use super::tests_export::{app, confirm, frame, kind, names, on_save, set, try_confirm, try_set};
use super::tests_print::press_control;
use super::tests_raster_formats::fields;
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/dialogs/tests_hpgl.rs");

#[test]
fn bad_hpgl_options_keep_the_dialog_open() {
    let (mut app, written) = app(1);
    app.run("ui.hpglOptionsDialog", json!({"path": "/out/a.plt"})).unwrap();
    frame(&mut app);
    for (field, value, want) in [
        ("hpglVersion", json!("hpgl3"), "`hpglVersion`"),
        ("curveTolerance", json!(20), "`curveTolerance`"),
        ("origin", json!("top"), "`origin`"),
        ("pens", json!(["#ff0000", "red"]), "`pens`"),
        ("pens", json!([]), "`pens`"),
        // More pens than a plot takes: drawn without rows, refused by OK.
        ("pens", json!(vec!["#000000"; 300]), "`pens`"),
        ("sortPaths", json!("yes"), "`sortPaths`"),
        // An artboard the document doesn't have.
        ("artboard", json!(3), "artboard"),
        ("useArtboards", json!("yes"), "useArtboards"),
    ] {
        let before = fields(&app).get(field).and_then(|v| serde_json::to_value(v).ok());
        // A value the row can't hold is refused as it is set, the others by OK.
        let e = match try_set(&mut app, field, value.clone()) {
            Err(e) => e,
            Ok(()) => {
                frame(&mut app);
                try_confirm(&mut app).unwrap_err()
            }
        };
        assert!(e.contains(want), "{field} {value}: {e}");
        assert_eq!(kind(&app).as_deref(), Some("hpglOptions"));
        // A field the dialog doesn't have was never set: there is nothing to put back.
        if let Some(before) = before {
            set(&mut app, field, before);
        }
    }
    assert!(written.borrow().is_empty());
    assert!(app.ui.hpgl_options.is_null(), "nothing is remembered from a refused OK");
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/a.plt"]);
}

/// A press of Add adds one pen, a press of a pen's Remove removes that pen, a press of a pen's swatch opens one picker
/// whose color that pen takes, and a press of One Pen per Color sets the table aside, though the rows' bodies run more
/// than once in the pass that reads the press.
#[test]
fn pen_rows_apply_each_press_once() {
    let (mut app, _) = app(1);
    app.run("ui.hpglOptionsDialog", json!({})).unwrap();
    set(&mut app, "pens", json!(["#ff0000", "#000000"]));
    frame(&mut app);
    press_control(&mut app, json!({"name": "Add", "role": "Button"}));
    frame(&mut app);
    assert_eq!(pens(&fields(&app)), json!(["#ff0000", "#000000", "#000000"]));
    press_control(&mut app, json!({"name": "Remove", "role": "Button", "index": 0}));
    frame(&mut app);
    assert_eq!(pens(&fields(&app)), json!(["#000000", "#000000"]));
    // The second pen's swatch opens the picker over the dialog; its OK colors that pen alone.
    press_control(&mut app, json!({"name": "Pen color", "role": "ColorWell", "index": 1}));
    frame(&mut app);
    let open = |app: &VectorcraftApp| app.dialogs().map_or(0, |d| d.with(|h| h.open_dialogs().len()));
    assert_eq!(open(&app), 2, "one picker opens on the dialog");
    set(&mut app, "color", json!("#00ff00"));
    confirm(&mut app);
    frame(&mut app);
    assert_eq!((open(&app), kind(&app).as_deref()), (1, Some("hpglOptions")));
    assert_eq!(pens(&fields(&app)), json!(["#000000", "#00ff00"]));
    press_control(&mut app, json!({"name": "One Pen per Color", "role": "RadioButton"}));
    frame(&mut app);
    let d = fields(&app);
    assert!(pens(&d).is_null());
    assert_eq!(serde_json::to_value(d.get("__pens")).unwrap(), json!(["#000000", "#00ff00"]));
}

/// A save panel that is canceled opens HP-GL Options again, with the options remembered before.
#[test]
fn a_canceled_save_panel_keeps_hpgl_options_open() {
    let (mut app, written) = app(1);
    app.ui.hpgl_options = json!({"origin": "center"});
    on_save(|_| None);
    app.run("ui.hpglOptionsDialog", json!({})).unwrap();
    set(&mut app, "origin", json!("bottomLeft"));
    frame(&mut app);
    confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some("hpglOptions"));
    assert_eq!(text(&fields(&app), "origin"), "bottomLeft");
    assert_eq!(app.ui.hpgl_options, json!({"origin": "center"}));
    assert!(written.borrow().is_empty());
    on_save(|_| Some("/out/d.plt".to_string()));
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/d.plt"]);
    assert_eq!(app.ui.hpgl_options["origin"], "bottomLeft");
}

/// A save panel that answers later leaves the options remembered before until it answers:
/// canceled, they stay; answered, the export remembers the dialog's.
#[test]
fn an_off_thread_save_panel_remembers_hpgl_options_when_it_answers() {
    let (mut app, _) = app(1);
    // A panel this test answers itself, while the frames run.
    let shown = crate::tests_picks::scripted(&mut app);
    let ctx = app.ui_ctx().clone().expect("a test app has a window");
    app.ui.hpgl_options = json!({"origin": "center"});
    for (asked, answer) in [None, Some("/out/e.plt")].into_iter().enumerate() {
        app.run("ui.hpglOptionsDialog", json!({})).unwrap();
        set(&mut app, "origin", json!("bottomLeft"));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(shown.requests().len(), asked + 1, "the save panel is showing");
        assert_eq!(app.ui.hpgl_options, json!({"origin": "center"}), "not remembered while the panel is open");
        match answer {
            Some(path) => shown.answer_saved(path, None),
            None => shown.cancel(),
        }
        crate::tests_picks::poll(&mut app, &ctx);
    }
    assert_eq!(shown.written(), ["/out/e.plt"], "the canceled panel wrote nothing");
    assert_eq!(app.ui.hpgl_options["origin"], "bottomLeft");
}

/// OK after another document has become the active one closes HP-GL Options and writes nothing, so
/// the other document is not written to the path chosen for the first.
#[test]
fn hpgl_options_write_nothing_after_another_document_became_active() {
    let (mut app, written) = app(1);
    app.run("ui.hpglOptionsDialog", json!({"path": "/out/first.plt"})).unwrap();
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some("hpglOptions"));
    confirm(&mut app);
    assert!(kind(&app).is_none());
    assert!(written.borrow().is_empty(), "nothing is written over the first document's path");
    // Opened for the document that is active, OK writes it.
    app.run("window.nextDocument", json!({})).unwrap();
    app.run("ui.hpglOptionsDialog", json!({"path": "/out/first.plt"})).unwrap();
    confirm(&mut app);
    assert_eq!(names(&written), ["/out/first.plt"]);
}
