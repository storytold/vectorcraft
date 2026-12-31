use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;

/// An app with one document and the dialog open.
fn opened() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    frame(&mut app);
    reopen(&mut app);
    app
}

fn reopen(app: &mut VectorcraftApp) {
    assert_eq!(app.run("tool.settings", json!({"tool": "selection"})), Ok(json!({"dialog": KIND})));
    frame(app);
}

fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window");
    crate::testing::app_frame(app, &ctx, Default::default());
}

/// Sets `values` in the open dialog and answers it.
fn answer(app: &mut VectorcraftApp, values: &[(&str, Value)], ok: bool) {
    let ctx = app.ui_ctx.clone().expect("a window");
    let host = app.dialogs().expect("a dialog host");
    let id = host.with(|h| h.open_dialogs().pop()).expect("the dialog is open").id;
    for (key, value) in values {
        host.with(|h| h.set_json_field(&ctx, id, key, value.clone())).unwrap_or_else(|e| panic!("{key}: {e:?}"));
    }
    host.with(|h| if ok { h.confirm_by_id(&ctx, id) } else { h.cancel_by_id(&ctx, id) });
    frame(app);
    frame(app);
    assert!(host.with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()), "the dialog closed");
}

fn prefs(app: &mut VectorcraftApp) -> Value {
    app.run("prefs.get", json!({})).unwrap()["prefs"].take()
}

/// The dialog holds every choice of the Selection Options menu and the two rotation preferences. OK saves the changed
/// ones with no undo step, and Cancel saves none.
#[test]
fn ok_saves_the_changed_preferences_and_cancel_saves_none() {
    let mut app = opened();
    let undo = app.session.active().unwrap().history.undo.len();
    let before = prefs(&mut app);
    let changes = [
        ("marqueeSelection", json!("enclosed")),
        ("selectInsideUnfilledShapes", json!(!before["selectInsideUnfilledShapes"].as_bool().unwrap())),
        ("rotationAngleTicks", json!(true)),
        ("rotationTickStep", json!(10.0)),
    ];
    answer(&mut app, &changes, false);
    assert_eq!(prefs(&mut app), before, "Cancel saves nothing");

    reopen(&mut app);
    answer(&mut app, &changes, true);
    let mut after = before.clone();
    for (key, value) in &changes {
        after[*key] = value.clone();
        assert_eq!(app.ui.engine_prefs[*key], *value, "the preferences to save hold {key}");
    }
    assert_eq!(prefs(&mut app), after, "OK saves the four and leaves the rest");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// A preference that something else changed while the dialog was open keeps its new value when its row was left alone.
#[test]
fn ok_leaves_a_preference_whose_row_was_not_changed() {
    let mut app = opened();
    let isolate = app.session.prefs.double_click_to_isolate;
    app.run("prefs.set", json!({"key": "doubleClickToIsolate", "value": !isolate})).unwrap();
    answer(&mut app, &[("marqueeSelection", json!("directional"))], true);
    assert_eq!(app.session.prefs.double_click_to_isolate, !isolate);
    assert_eq!(app.session.prefs.marquee_selection, "directional");
}

/// Each choice of the menu has a value in the dialog.
#[test]
fn the_dialog_holds_every_choice_of_the_menu() {
    let app = opened();
    let fields = app.dialogs().unwrap().with(|h| h.open_dialogs().pop()).and_then(|d| d.fields).expect("the dialog's fields");
    for option in &OPTIONS {
        let want = option.rule().map_or_else(|| json!(option.is_on(&app.session.prefs)), |_| json!("touching"));
        assert_eq!(fields[option.key()], want, "{}", option.id);
    }
}
