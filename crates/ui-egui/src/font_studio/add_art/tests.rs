use craft::ui::contract::{ListDrag, Role};
use craft::ui::list::{List, ListRow};
use vectorcraft_engine::Session;

use super::*;
use crate::tests::panel_harness::Panel;

/// An app with two selected rectangles, 100 points tall, the second one left of the first. → the app and the ids from
/// left to right.
fn app() -> (VectorcraftApp, [u64; 2]) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let mut rectangle = |x| app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 60, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let (right, left) = (rectangle(200), rectangle(20));
    app.run("select.set", json!({"ids": [right, left]})).unwrap();
    (app, [left, right])
}

fn open_id(app: &VectorcraftApp) -> Option<DialogId> {
    app.dialogs().unwrap().with(|host| host.open_dialogs().last().map(|dialog| dialog.id))
}

fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), open_id(app).unwrap());
    app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, field, value))
}

fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().unwrap().with(|host| host.get::<AddArtDialog>().and_then(StackDialog::json_fields)).unwrap()
}

fn problem(app: &VectorcraftApp) -> Option<String> {
    app.dialogs().unwrap().with(|host| host.get::<AddArtDialog>().unwrap().problem())
}

/// The objects the open dialog lists.
fn listed(app: &VectorcraftApp) -> Vec<u64> {
    app.dialogs()
        .unwrap()
        .with(|host| host.get::<AddArtDialog>().map(|dialog| dialog.items.iter().map(|item| item.id.0).collect()))
        .unwrap_or_default()
}

fn pump_dialogs(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::dialogs::host::pump(app, &ctx);
}

fn held(app: &VectorcraftApp) -> Option<HeldOk> {
    app.dialogs().unwrap().with(|host| host.held_state(dialog_id(CMD)))
}

/// Presses OK as a command and runs the host pump, which adds the characters. The dialog closes when they were added.
fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), open_id(app).unwrap());
    app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    pump_dialogs(app);
    if held(app) == Some(HeldOk::Accepted) {
        assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)));
        pump_dialogs(app);
    }
}

fn ready(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|host| host.get::<AddArtDialog>().unwrap().ready())
}

fn boards(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.artboards.iter().map(|board| board.name.clone()).collect()
}

/// The menu item opens Create Font and the dialog, OK stays off until the characters match the art, and OK adds them.
#[test]
fn the_menu_item_adds_the_selected_art() {
    let (mut app, [left, right]) = app();
    let undo = app.session.active().unwrap().history.undo.len();
    let (id, params) = crate::menus::click_target("Add Selection as Characters…", CMD, &Value::Null);
    crate::menus::invoke(&mut app, &id, params);
    assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open));
    assert_eq!(listed(&app), [left, right]);
    assert!(problem(&app).is_some(), "nothing is typed yet");

    set(&app, "characters", json!("V")).unwrap();
    pump_dialogs(&mut app);
    let reason = problem(&app).unwrap();
    assert!(reason.starts_with("Enter one character for each object. Objects: 2, characters: 1."), "{reason}");
    ok(&mut app);
    assert!(open_id(&app).is_some(), "OK is off");

    set(&app, "characters", json!("V W")).unwrap();
    set(&app, "art", json!("copy")).unwrap();
    pump_dialogs(&mut app);
    assert_eq!(problem(&app), None);
    ok(&mut app);
    assert!(open_id(&app).is_none());
    assert_eq!(boards(&app)[1..], ["U+0056", "U+0057"]);
    assert_eq!(app.ui.status, "Characters added: 2");
    assert_eq!(app.view().map(|view| view.artboard), Some(1), "the view goes to the first new artboard");
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert!(st.doc.node(NodeId(left)).is_some() && !st.selection.objects.contains(&NodeId(left)), "the copy is placed");
}

#[test]
fn the_menu_item_needs_selected_art() {
    let (mut app, _) = app();
    assert!(crate::menus::enabled(&app, CMD));
    assert!(app.run(CMD, json!({"characters": "AB"})).is_err());
    app.run("select.none", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, CMD));
    assert_eq!(app.run(CMD, json!({})).unwrap_err(), "Select the art to add.");
    assert!(app.ui.font_studio.is_none() && open_id(&app).is_none());
}

#[test]
fn wrong_field_values_are_refused() {
    let (mut app, _) = app();
    app.run(CMD, json!({})).unwrap();
    set(&app, "scale", json!(250)).unwrap();
    let before = fields(&app);
    assert_eq!(before, json!({"characters": "", "art": "move", "scale": 250.}));
    for (field, wrong) in [("characters", json!(5)), ("art", json!("link")), ("scale", json!(0)), ("scale", json!("50")), ("order", json!("AB"))] {
        assert!(set(&app, field, wrong.clone()).is_err(), "{field}: {wrong}");
        assert_eq!(fields(&app), before);
    }
    // A refused field undoes the ones set with it.
    crate::dialogs::batch::refused_in::<AddArtDialog>(&app, &[("characters", json!("AB")), ("art", json!("link"))]);
    assert_eq!(fields(&app), before);
    set(&app, "scale", Value::Null).unwrap();
    assert_eq!(fields(&app)["scale"], Value::Null);
}

/// OK pressed after another document came to the front adds nothing there.
#[test]
fn it_works_on_the_document_it_was_opened_on() {
    let (mut app, _) = app();
    app.run(CMD, json!({})).unwrap();
    set(&app, "characters", json!("VW")).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    ok(&mut app);
    assert_eq!(boards(&app).len(), 1);
    assert_eq!(app.ui.status, "Add Selection as Characters works on the document it was opened on");
    assert_eq!(problem(&app).as_ref(), Some(&app.ui.status));
    assert!(app.session.set_active(0));
    pump_dialogs(&mut app);
    assert!(ready(&app) && held(&app).is_none(), "the reason goes with the other document");
    ok(&mut app);
    assert_eq!(boards(&app)[1..], ["U+0056", "U+0057"]);
}

/// Add is off until the typed characters passed their check, and a click on it adds them once.
#[test]
fn add_waits_for_the_check_of_the_values() {
    let (app, _) = app();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.app().run(CMD, json!({})).unwrap();
    set(&panel.app(), "characters", json!("VW")).unwrap();
    assert!(!ready(&panel.app()), "nothing has checked the characters");
    pump_dialogs(&mut panel.app());
    assert!(ready(&panel.app()));
    set(&panel.app(), "characters", json!("V")).unwrap();
    assert!(!ready(&panel.app()), "the check was of other characters");
    set(&panel.app(), "characters", json!("VW")).unwrap();
    panel.frame();
    panel.frame();
    panel.click_role("Add", Role::BUTTON);
    panel.frame();
    panel.frame();
    assert!(open_id(&panel.app()).is_none(), "the dialog closes once the characters are added");
    assert_eq!(boards(&panel.app())[1..], ["U+0056", "U+0057"]);
}

/// Enter in Scale sets the scale and adds the characters.
#[test]
fn enter_in_the_scale_adds_the_characters() {
    let (app, [left, _]) = app();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.app().run(CMD, json!({})).unwrap();
    set(&panel.app(), "characters", json!("VW")).unwrap();
    set(&panel.app(), "scale", json!(100)).unwrap();
    panel.frame();
    panel.frame();
    panel.click_role("Scale", Role::SPIN_BUTTON);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("50");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert!(open_id(&panel.app()).is_none(), "one Enter is enough");
    assert_eq!(boards(&panel.app())[1..], ["U+0056", "U+0057"]);
    let width = panel.app().session.active().unwrap().doc.node(NodeId(left)).unwrap().geometric_bounds().unwrap().width();
    assert!((width - 30.).abs() < 1e-6, "{width}");
}

/// A running script refuses the characters once; Add stays on, so that it can be pressed again when the script ended.
#[test]
fn add_can_be_pressed_again_after_a_running_script_refused_it() {
    let (mut app, _) = app();
    app.run(CMD, json!({})).unwrap();
    set(&app, "characters", json!("VW")).unwrap();
    pump_dialogs(&mut app);
    app.session.script_frames = true;
    app.session.execute("script.run", &json!({"source": "confirm('Continue?');", "name": "waiting.js"})).unwrap();
    assert!(app.session.script_pump().is_none() && app.session.script_running());
    ok(&mut app);
    assert!(matches!(held(&app), Some(HeldOk::Refused(reason)) if reason.as_str() == app.ui.status), "{}", app.ui.status);
    assert_eq!(boards(&app).len(), 1);
    assert!(ready(&app));
    assert!(app.session.script_abandon());
    ok(&mut app);
    assert!(open_id(&app).is_none());
    assert_eq!(boards(&app)[1..], ["U+0056", "U+0057"]);
}

/// OK given before the values were checked keeps the dialog open with what was typed when they turn out wrong.
#[test]
fn what_was_typed_is_kept_when_the_art_cannot_be_added() {
    let (mut app, ids) = app();
    app.run(CMD, json!({})).unwrap();
    set(&app, "characters", json!("V")).unwrap();
    set(&app, "art", json!("copy")).unwrap();
    ok(&mut app);
    assert!(app.ui.status.starts_with("Enter one character for each object. Objects: 2, characters: 1."), "{}", app.ui.status);
    assert_eq!(boards(&app).len(), 1);
    assert!(matches!(held(&app), Some(HeldOk::Refused(reason)) if reason.as_str() == app.ui.status), "OK is answered with the reason");
    assert_eq!(fields(&app), json!({"characters": "V", "art": "copy", "scale": null}));
    assert_eq!(listed(&app), ids);
    set(&app, "characters", json!("VW")).unwrap();
    ok(&mut app);
    assert!(open_id(&app).is_none());
    assert_eq!(boards(&app)[1..], ["U+0056", "U+0057"]);
}

/// A sequence in the Characters field maps the artboards in order, so one more would leave it short.
#[test]
fn a_character_sequence_in_the_window_is_refused() {
    let (app, _) = app();
    let mut panel = Panel::new(app, super::super::show);
    panel.room(egui::vec2(900., 1000.));
    panel.app().run("type.createFont", json!({})).unwrap();
    panel.frame();
    panel.app().ui.font_studio.as_mut().unwrap().sequence = "A".into();
    panel.frame();
    assert_eq!(panel.app().run(CMD, json!({})).unwrap_err(), ARTBOARD_NAME_MAPPING_GUIDANCE);
    panel.click("Add Selection as Characters…");
    panel.frame();
    assert!(open_id(&panel.app()).is_none());
    assert_eq!(panel.app().ui.font_studio.as_ref().unwrap().error, ARTBOARD_NAME_MAPPING_GUIDANCE);

    panel.app().ui.font_studio.as_mut().unwrap().sequence.clear();
    panel.app().run(CMD, json!({})).unwrap();
    assert!(open_id(&panel.app()).is_some());
}

/// The art stands on the baseline the window shows, also before Save Settings.
#[test]
fn unsaved_font_settings_place_the_art() {
    let (app, [left, _]) = app();
    let mut panel = Panel::new(app, super::super::show);
    panel.app().run("type.createFont", json!({})).unwrap();
    panel.frame();
    panel.app().ui.font_studio.as_mut().unwrap().baseline = Some(700);
    panel.frame();
    let mut app = panel.app();
    app.run("select.set", json!({"ids": [left]})).unwrap();
    app.run(CMD, json!({})).unwrap();
    set(&app, "characters", json!("V")).unwrap();
    pump_dialogs(&mut app);
    ok(&mut app);
    let doc = &app.session.active().unwrap().doc;
    let board = doc.artboards.last().unwrap();
    assert_eq!(board.name, "U+0056");
    let bottom = doc.node(NodeId(left)).unwrap().geometric_bounds().unwrap().y1;
    let baseline = (bottom - board.rect.y0) / board.rect.height();
    assert!((baseline - 0.7).abs() < 1e-6, "{baseline}");
}

/// Characters whose art can't export yet are named once the art is added.
#[test]
fn unfinished_outlines_are_named() {
    let (mut app, _) = app();
    let open = app.run("path.create", json!({"d": "M 300 0 L 360 0 L 360 100"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [open]})).unwrap();
    app.run(CMD, json!({})).unwrap();
    set(&app, "characters", json!("V")).unwrap();
    ok(&mut app);
    let template = "Characters added: {count}. Check their outlines before you export: {characters}";
    let filled = |template: &str| crate::i18n::fmt(template, &[("count", "1"), ("characters", "V")]);
    assert_eq!(app.ui.status, filled(template));
    let ru = crate::i18n::tests::lang("ru");
    let russian = crate::i18n::tr(ru, template);
    assert_ne!(russian, template);
    assert_eq!(crate::i18n::in_language(ru, || crate::chrome::status_bar::status_message(&app)), filled(russian));
}

/// Clearing the automatic scale starts from the scale the art would have got.
#[test]
fn a_scale_starts_at_the_one_that_fits() {
    let (mut app, _) = app();
    app.run("file.new", json!({"width": 600, "height": 1000})).unwrap();
    app.run("artboard.rename", json!({"index": 0, "name": "A"})).unwrap();
    // The artboard has 800 points above its baseline.
    let art = app.run("shape.rectangle", json!({"x": 2000, "y": 0, "width": 400, "height": 1600})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [art]})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.app().run(CMD, json!({})).unwrap();
    set(&panel.app(), "characters", json!("B")).unwrap();
    for _ in 0..3 {
        panel.frame();
    }
    assert_eq!(fields(&panel.app())["scale"], Value::Null);
    panel.click("Fit the glyph artboards");
    panel.frame();
    let scale = fields(&panel.app())["scale"].as_f64().unwrap();
    assert!((scale - 50.).abs() < 1e-6, "{scale}");
}

/// The button of the Glyphs tab opens the dialog, and is off without selected art.
#[test]
fn the_button_needs_selected_art() {
    const BUTTON: &str = "Add Selection as Characters…";
    let (mut app, ids) = app();
    app.run("type.createFont", json!({})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let mut panel = Panel::new(app, super::super::show);
    panel.room(egui::vec2(900., 1000.)).frame();
    assert!(!panel.enabled(BUTTON));
    panel.app().run("select.set", json!({"ids": ids})).unwrap();
    panel.frame();
    panel.click(BUTTON);
    panel.frame();
    assert_eq!(listed(&panel.app()), ids);
}

/// Draws a row that carries the selected art of the front document beside the Create Font window.
fn art_and_window(app: &mut VectorcraftApp, ui: &mut Ui) {
    let st = app.session.active().unwrap();
    let payload = PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
    ui.allocate_ui(egui::vec2(160., 80.), |ui| {
        let keys = keyed(&[0_usize], |key: &usize| *key);
        List::<usize>::new("Artwork")
            .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
            .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
    });
    super::super::show(app, ui);
}

/// The canvas with the Create Font window over it, and the dialogs.
fn canvas_and_window(app: &mut VectorcraftApp, ui: &mut Ui) {
    crate::canvas::show(app, ui);
    super::super::show(app, ui);
    crate::tests::picks::dialogs(app, ui);
}

/// Art moved with the Selection tool from the canvas onto the window opens the dialog and stays where it was.
#[test]
fn art_dragged_from_the_canvas_opens_the_dialog() {
    let (mut app, ids) = app();
    app.run("type.createFont", json!({})).unwrap();
    app.select_tool("selection");
    let mut panel = Panel::new(app, canvas_and_window);
    panel.room(egui::vec2(1600., 1000.)).frame();
    panel.frame();
    let window = panel.rect_role("Create Font", Role::DIALOG);
    // Move the view so that the left rectangle shows beside the window.
    let on_art = craft_geom::Point::new(50., 50.);
    let shown = panel.app().canvas_view().unwrap().to_doc(egui::pos2(window.left() / 2., window.center().y));
    panel.app().view_mut().unwrap().center += on_art - craft_geom::Point::new(shown.x, shown.y);
    panel.frame();
    let at = panel.app().canvas_view().unwrap().to_screen(on_art);
    assert!(!window.contains(at), "the art shows beside the window: {at:?} {window:?}");
    let before = panel.app().session.active().unwrap().doc.clone();

    panel.drag_hold_between(at, at + egui::vec2(20., 0.));
    panel.frame_with(vec![egui::Event::PointerMoved(window.center())]);
    panel.frame();
    assert!(craft::ui::runtime::drag::mark(panel.ctx()).is_some(), "the window takes the art");
    panel.release();
    panel.frame();
    assert_eq!(listed(&panel.app()), ids);
    assert!(*panel.app().session.active().unwrap().doc == *before, "the art stays on the canvas");
}

/// The window takes art of the document in front, and none of another document.
#[test]
fn art_of_another_document_is_not_taken() {
    let (mut app, ids) = app();
    app.run("type.createFont", json!({})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    assert!(app.session.set_active(0));
    let mut panel = Panel::new(app, art_and_window);
    panel.room(egui::vec2(1200., 1000.)).frame();
    panel.frame();
    let from = panel.rect_role("Dragged artwork", Role::LIST_ITEM).center();
    let to = panel.rect_role("Create Font", Role::DIALOG).center();

    panel.drag_hold_between(from, to);
    assert!(craft::ui::runtime::drag::mark(panel.ctx()).is_some(), "the window takes the art");
    assert!(panel.app().session.set_active(1));
    panel.frame();
    assert!(craft::ui::runtime::drag::mark(panel.ctx()).is_none(), "the art is not of the document in front");
    panel.release();
    panel.frame();
    assert!(listed(&panel.app()).is_empty());

    assert!(panel.app().session.set_active(0));
    panel.frame();
    panel.drag_between(from, to, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(listed(&panel.app()), ids);
}
