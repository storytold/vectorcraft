use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;

/// A windowed app with one selected text object in Source Sans 3.
fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let text = json!({"x": 20, "y": 60, "text": "Compare", "font": "Source Sans 3"});
    let id = app.run("text.create", text).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app
}

/// Opens the dialog as the menu item does.
fn open_from_menu(app: &mut VectorcraftApp) {
    let (id, p) = crate::menus::click_target("Compare Fonts…", CMD, &Value::Null);
    crate::menus::invoke(app, &id, p);
}

fn open_id(app: &VectorcraftApp) -> Option<DialogId> {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().map(|d| d.id))
}

fn set_fonts(app: &VectorcraftApp, fonts: Value) -> Result<(), String> {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), open_id(app).unwrap());
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "fonts", fonts))
}

fn fonts(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().and_then(|d| d.fields.clone())).unwrap()["fonts"].clone()
}

/// Presses Compare and runs the host pump, which starts the comparison.
fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), open_id(app).unwrap());
    app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
}

/// The dialog opens on the two fonts used last other than the text's own, and Compare shows the text
/// in the fonts it holds without changing the document.
#[test]
fn it_opens_on_the_recent_fonts_and_starts_the_comparison() {
    let mut app = app();
    for font in ["JetBrains Mono", "Source Sans 3", "Inter"] {
        app.note_recent_font(font);
    }
    let undo = app.session.active().unwrap().history.undo.len();
    open_from_menu(&mut app);
    assert_eq!(fonts(&app), json!([{"font": "Inter"}, {"font": "JetBrains Mono"}]));
    let chosen = json!([{"font": "Inter", "style": "Medium"}, {"font": "Source Serif 4"}, {"font": "JetBrains Mono"}]);
    set_fonts(&app, chosen.clone()).unwrap();
    assert_eq!(fonts(&app), chosen);
    ok(&mut app);
    assert!(crate::canvas::font_comparison::active(&app), "{}", app.ui.status);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

#[test]
fn aliases_only_offer_one_entry_per_family() {
    const FAMILY: &str = "Compare Fonts Dialog 21433";
    const ALIAS: &str = "CompareFontsDialog21433-Regular";
    let db = FontDb::global();
    let bytes = vectorcraft_text::test_fonts::localized_font(FAMILY, "比較ダイアログ21433", "Regular", ALIAS).unwrap();
    assert_eq!(db.add_font(bytes), 1);
    let _steady = vectorcraft_text::test_fonts::steady_fonts(db);

    let recent = [ALIAS.to_owned(), FAMILY.to_owned(), "Inter".to_owned()];
    let menu = [FAMILY.to_owned(), "JetBrains Mono".to_owned(), "Inter".to_owned()];
    let choices = offered(&recent, &menu, "JetBrains Mono");
    let mut values = CompareValues::default();
    for _ in 0..3 {
        add_font(&mut values, &choices);
    }
    assert_eq!(values.param(), json!([{"font": FAMILY}, {"font": "Inter"}, {"font": "JetBrains Mono"}]));
    assert!(values.problem().is_none());

    assert_eq!(offered(&recent, &menu, ALIAS), ["Inter", "JetBrains Mono", FAMILY]);
    values.fonts.push(FontChoice { font: ALIAS.to_owned(), style: None });
    assert_eq!(values.problem(), Some("Choose each font and style once"));
}

/// The dialog refuses fewer than two fonts, more than six, a font twice and unknown fonts and styles,
/// and keeps the fonts it had.
#[test]
fn wrong_fonts_are_refused() {
    let mut app = app();
    open_from_menu(&mut app);
    let before = fonts(&app);
    let inter = json!({"font": "Inter"});
    for wrong in [
        json!([inter]),
        json!([inter, inter]),
        json!([inter, {"font": "No Such Font 21433"}]),
        json!([inter, {"font": "Source Serif 4", "style": "No Such Style"}]),
        json!([
            inter,
            {"font": "Inter", "style": "Medium"},
            {"font": "Source Serif 4"},
            {"font": "JetBrains Mono"},
            {"font": "Source Sans 3"},
            {"font": "Source Sans 3", "style": "Regular"},
            {"font": "Source Sans 3", "style": "Bold"},
        ]),
    ] {
        assert!(set_fonts(&app, wrong.clone()).is_err(), "{wrong}");
        assert_eq!(fonts(&app), before);
    }
}

/// The menu item needs exactly one selected text object.
#[test]
fn the_menu_item_needs_one_text_object() {
    let mut app = app();
    assert!(crate::menus::enabled(&app, CMD));
    app.run("select.none", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, CMD));
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert!(!crate::menus::enabled(&app, CMD), "a shape holds no text");
    assert!(app.run(CMD, json!({})).is_err());
}

/// Add Font passes over a family that is no longer available.
#[test]
fn add_font_skips_a_removed_family() {
    let offered = ["No Such Family".to_owned(), "Inter".to_owned()];
    let next = next_font(&CompareValues::default(), &offered).unwrap();
    assert_eq!(next.font, "Inter");
}

/// Text that can't be compared is refused before the user chooses fonts.
#[test]
fn the_dialog_does_not_open_on_empty_text() {
    let mut app = app();
    let id = app.session.active().unwrap().selection.objects[0];
    app.run("text.setText", json!({"id": id.0, "text": ""})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let error = app.run(CMD, json!({})).unwrap_err();
    assert!(error.contains("the text object is empty"), "{error}");
    assert!(open_id(&app).is_none());
}

#[test]
fn presentation_mode_disables_the_menu_and_closes_the_dialog() {
    let mut app = app();
    open_from_menu(&mut app);
    assert!(open_id(&app).is_some());
    app.run("view.presentation", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, CMD));

    // The error and the status bar's line are in English, whatever language the interface has.
    let reason = "Compare Fonts is unavailable in Presentation Mode";
    let ctx = app.ui_ctx.clone().unwrap();
    crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || {
        assert_eq!(app.run(CMD, json!({})).unwrap_err(), reason);
        crate::dialogs::host::pump(&mut app, &ctx);
    });
    assert_eq!(app.ui.status, reason);
    assert!(open_id(&app).is_none());
    assert!(!font_comparison::active(&app));
}

/// Compare pressed after another document came to the front starts nothing there.
#[test]
fn it_works_on_the_document_it_was_opened_on() {
    let mut app = app();
    open_from_menu(&mut app);
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    ok(&mut app);
    assert!(!crate::canvas::font_comparison::active(&app));
    assert_eq!(app.ui.status, "Compare Fonts works on the document it was opened on");
}

/// Add Font adds a row up to the sixth, and Remove takes one away down to the second.
#[test]
fn rows_are_added_and_removed_within_the_limits() {
    // The panel gives the app its own window, so the dialog opens after it: one opened before stays in the old window.
    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    open_from_menu(&mut panel.app());
    panel.frame();
    let count = |panel: &Panel| fonts(&panel.app()).as_array().unwrap().len();
    for rows in 3..=6 {
        panel.click("Add Font");
        assert_eq!(count(&panel), rows);
        let message = format!("{rows} fonts selected for comparison");
        assert_eq!(panel.take_said().iter().filter(|text| text.as_str() == message.as_str()).count(), 1);
    }
    panel.click("Add Font");
    assert_eq!(count(&panel), 6, "six fonts are the most");
    let third = fonts(&panel.app())[2].clone();
    panel.click("Remove Font 2");
    assert_eq!(count(&panel), 5);
    assert_eq!(fonts(&panel.app())[1], third);
    for rows in [4, 3, 2] {
        panel.click("Remove Font 1");
        assert_eq!(count(&panel), rows);
    }
    assert!(panel.focused("Add Font"));
    panel.click("Remove Font 1");
    assert_eq!(count(&panel), 2);
}
