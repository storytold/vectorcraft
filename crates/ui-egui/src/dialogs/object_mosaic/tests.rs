use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::{HeldOk, StackDialog as _, dialog_id};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;

include!("../../tests/support/dialogs/object_mosaic/tests.rs");

fn open_from_menu(app: &mut VectorcraftApp) {
    let entry = crate::menus::menu_entries(app).into_iter().find(|e| e.label == "Create Object Mosaic…").expect("menu item");
    let (cmd, params) = crate::menus::click_target(&entry.label, entry.command.as_deref().unwrap(), &entry.params);
    crate::menus::invoke(app, &cmd, params);
}

/// A refused batch puts back a height that Constrain Ratio made follow the width.
#[test]
fn a_refused_batch_keeps_a_height_out_of_proportion() {
    let mut app = app_with_image();
    open(&mut app, &json!({})).unwrap();
    for (field, value) in [("lock", json!(false)), ("constrain", json!("width")), ("width", json!(60)), ("height", json!(50))] {
        set(&mut app, field, value).unwrap();
    }
    let before = fields(&mut app);
    crate::dialogs::batch::refused_in::<ObjectMosaicDialog>(&app, &[("lock", json!(true)), ("rows", json!(2.5))]);
    assert_eq!(fields(&mut app), before);
}

/// Constrain Ratio keeps the new size in the image's proportions from the side it names; Resize Using
/// Percentages shows the same size as percentages; Use Ratio makes the tiles square from the kept side's count.
#[test]
fn constrain_ratio_percentages_and_use_ratio_set_the_fields() {
    let mut app = app_with_image();
    open(&mut app, &json!({"columns": 10, "rows": 10})).unwrap();
    let ctx = crate::testing::ui_context();
    set(&mut app, "lock", json!(true)).unwrap();
    set(&mut app, "width", json!(300)).unwrap();
    assert_eq!(number_of(&mut app, "height"), 150.0, "height follows the width");
    // Percentages: 300 × 150 pt of a 100 × 50 pt image is 300%.
    set(&mut app, "percentages", json!(true)).unwrap();
    assert_eq!((number_of(&mut app, "width"), number_of(&mut app, "height")), (300.0, 300.0));
    // Use Ratio: 10 columns across 300 pt are 30 pt tiles, so 5 rows down 150 pt.
    with_dialog(&mut app, |d| d.use_ratio = true);
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!((number_of(&mut app, "columns"), number_of(&mut app, "rows")), (10.0, 5.0));
    // Kept by height: 4 rows of 37.5 pt over 300 pt are 8 columns.
    set(&mut app, "constrain", json!("height")).unwrap();
    set(&mut app, "rows", json!(4)).unwrap();
    with_dialog(&mut app, |d| d.use_ratio = true);
    crate::dialogs::host::pump(&mut app, &ctx);
    assert_eq!((number_of(&mut app, "columns"), number_of(&mut app, "rows")), (8.0, 4.0));
    set(&mut app, "percentages", json!(false)).unwrap();
    assert_eq!((number_of(&mut app, "width"), number_of(&mut app, "height")), (300.0, 150.0));
    set(&mut app, "gray", json!(true)).unwrap();
    ok(&mut app);
    assert_eq!(mosaic(&app), Some((300.0, 150.0, 32)));
}

/// `ui.dialog.set` of Resize Using Percentages shows the new size the other way, as the checkbox
/// does, so OK makes the same mosaic. A switch that would leave the command's range is refused:
/// the points stay and the note says why.
#[test]
fn setting_percentages_from_outside_keeps_the_size_or_is_refused() {
    let mut app = app_with_image();
    open(&mut app, &json!({"width": 200, "height": 100})).unwrap();
    set(&mut app, "percentages", json!(true)).unwrap();
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["height"], &f["percentages"]), (&json!(200.0), &json!(200.0), &json!(true)));
    ok(&mut app);
    assert_eq!(mosaic(&app).map(|m| (m.0, m.1)), Some((200.0, 100.0)));
    app.run("edit.undo", json!({})).unwrap();
    // 0.1 × 0.1 pt of a 1000 × 500 pt image are 0.01% × 0.02%, under the command's 0.1%: the
    // points stay, with the limit shown, and OK makes that size.
    select_image(&mut app);
    app.run("object.scale", json!({"sx": 1000, "sy": 1000})).unwrap();
    open(&mut app, &json!({"width": 0.1, "height": 0.1})).unwrap();
    assert!(set(&mut app, "percentages", json!(true)).is_err());
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["height"], &f["percentages"]), (&json!(0.1), &json!(0.1), &json!(false)));
    let note = with_dialog(&mut app, |d| d.note.as_ref().map(|n| n.as_str().to_owned())).flatten().unwrap();
    assert!(note.contains("`width` must be between 0.1"), "{note}");
    ok(&mut app);
    assert_eq!(mosaic(&app).map(|m| (m.0, m.1)), Some((0.1, 0.1)));
}

/// The image scaled from 100 × 50 pt to 200 × 100 pt while the dialog is open: `ui.dialog.set` runs
/// `sync` first, so Resize Using Percentages converts New Size against it, and OK makes the size shown.
/// With no image selected, switching is refused and the note asks for one.
#[test]
fn percentages_convert_against_the_image_scaled_while_the_dialog_is_open() {
    let ctx = crate::testing::ui_context();
    let control = |app: &mut VectorcraftApp, field: &str, value: Value| {
        let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"field": field, "value": value}));
        let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("expected an immediate reply") };
        r
    };
    let mut app = app_with_image();
    open(&mut app, &json!({"width": 200, "height": 100})).unwrap();
    app.run("object.scale", json!({"sx": 200, "sy": 200})).unwrap();
    let r = control(&mut app, "percentages", json!(true));
    assert_eq!(r["ok"], json!(true), "{r}");
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["height"], &f["percentages"]), (&json!(100.0), &json!(100.0), &json!(true)));
    app.run("object.scale", json!({"sx": 50, "sy": 50})).unwrap();
    // After the image went back to 100 × 50 pt: 100% of it is 100 × 50 pt.
    control(&mut app, "percentages", json!(false));
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["height"]), (&json!(100.0), &json!(50.0)));
    control(&mut app, "percentages", json!(true));
    app.run("object.scale", json!({"sx": 200, "sy": 200})).unwrap();
    ok(&mut app);
    assert_eq!(mosaic(&app).map(|m| (m.0, m.1)), Some((200.0, 100.0)), "100% of the image as it is on OK");
    app.run("edit.undo", json!({})).unwrap();
    // No image selected: the mode and sizes stay and the dialog asks for an image.
    select_image(&mut app);
    open(&mut app, &json!({})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    // The dialog keeps the text in English, so it also takes it away after a change of the language.
    crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || control(&mut app, "percentages", json!(true)));
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["percentages"]), (&json!(200.0), &json!(false)));
    let note = with_dialog(&mut app, |d| d.note.clone()).flatten();
    assert_eq!(note.as_deref(), Some(NO_IMAGE));
    select_image(&mut app);
    control(&mut app, "percentages", json!(true));
    let f = fields(&mut app);
    assert_eq!((&f["width"], &f["percentages"]), (&json!(100.0), &json!(true)));
    assert_eq!(with_dialog(&mut app, |d| d.note.is_none()), Some(true));
}

/// When the command refuses OK, the dialog stays open with its values and the reason; OK then makes
/// the mosaic as one undo step and closes it.
#[test]
fn a_refused_field_keeps_the_dialog_open() {
    let mut app = app_with_image();
    open(&mut app, &json!({"width": 80})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    ok(&mut app);
    assert_eq!(mosaic(&app), None);
    assert!(is_open(&mut app), "the dialog stays open");
    assert_eq!(number_of(&mut app, "width"), 80.0);
    let reason = with_dialog(&mut app, |d| d.held.refusal().map(|(reason, _)| reason.as_str().to_owned())).flatten().expect("a reason");
    assert!(reason.contains("image"), "{reason}");
    select_image(&mut app);
    let undo = app.session.doc().unwrap().history.undo.len();
    ok(&mut app);
    assert!(!is_open(&mut app));
    assert_eq!(mosaic(&app).map(|m| m.0), Some(80.0));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
}

/// #1000: the count the dialog holds reaches the command, so a count of 3.0 makes three columns.
#[test]
fn a_count_reaches_the_command() {
    let mut app = app_with_image();
    open_from_menu(&mut app);
    set(&mut app, "columns", json!(3.0)).unwrap();
    ok(&mut app);
    assert_eq!(mosaic(&app).map(|m| m.2), Some(30));
}

/// The warning of the dialog's notice: a refused Use Ratio's note in English, or the text of a held refusal.
fn warning(app: &mut VectorcraftApp) -> Option<String> {
    with_dialog(app, |d| d.note.clone().or_else(|| d.held.refusal().map(|(reason, _)| reason.as_str().to_owned()))).flatten()
}

/// Use Ratio as a click: the dialog asks, and the app works out the counts.
fn use_ratio(app: &mut VectorcraftApp) {
    with_dialog(app, |d| d.use_ratio = true).expect("an open dialog");
    crate::dialogs::host::pump(app, &crate::testing::ui_context());
}

/// The warning that OK or Use Ratio gave in another drawing shows only while the dialog is away
/// from its image: back on it, with the fields unchanged, the warning goes.
#[test]
fn a_warning_from_another_drawing_goes_on_return_to_the_original_image() {
    let mut app = app_with_image();
    open(&mut app, &json!({"columns": 2, "rows": 2})).unwrap();
    add_image(&mut app);
    let away = tl!("Return to the original drawing to create the mosaic.");

    ok(&mut app);
    assert_eq!(warning(&mut app).as_deref(), Some(away));
    sync(&mut app);
    assert_eq!(warning(&mut app).as_deref(), Some(away), "still away, the warning stays");
    app.run("document.activate", json!({"index": 0})).unwrap();
    sync(&mut app);
    assert_eq!(warning(&mut app), None, "back on the image, OK's warning goes");

    app.run("document.activate", json!({"index": 1})).unwrap();
    use_ratio(&mut app);
    assert_eq!(warning(&mut app).as_deref(), Some(away));
    app.run("document.activate", json!({"index": 0})).unwrap();
    sync(&mut app);
    assert_eq!(warning(&mut app), None, "back on the image, Use Ratio's warning goes");

    ok(&mut app);
    assert_eq!(mosaic(&app), Some((100.0, 50.0, 4)));
}

/// OK's warning and Use Ratio's are taken away each on its own: a later, different one from
/// Use Ratio leaves OK's to go as well once the dialog is back on its image.
#[test]
fn both_away_warnings_go_on_return_to_the_original_image() {
    let mut app = app_with_image();
    let source = image_id(&app);
    open(&mut app, &json!({"columns": 2, "rows": 2})).unwrap();
    add_image(&mut app);
    ok(&mut app);

    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("select.set", json!({"ids": []})).unwrap();
    use_ratio(&mut app);
    sync(&mut app);
    assert!(warning(&mut app).is_some(), "with no image selected the dialog is still away");
    app.run("select.set", json!({"ids": [source]})).unwrap();
    sync(&mut app);
    assert_eq!(with_dialog(&mut app, |d| d.held.refusal().is_none() && d.note.is_none()), Some(true), "{:?}", warning(&mut app));
}
