//! A script's ScriptUI dialog in the app: it opens when `show()` waits, takes clicks and changes
//! from the person and from `ui.dialog.confirm`, Enter and Escape, Stop, and quitting while it
//! waits.

use craft::automation::{ControlRequest, Reply};
use craft::ui::dialog::StackDialog as _;
use serde_json::{Value, json};
use vectorcraft_engine::script::{UiEvent, UiKind, UiValue};

use super::script_dialogs::{app, frame, is_open, key, open_id, pump};
use crate::dialogs::color_picker;
use crate::dialogs::script_run::{CLOSE_KIND, CloseQuestion, GROWTH_KIND, GrowthQuestion, NOTICE_KIND, ScriptNotice, with_host};
use crate::dialogs::script_window::{self, KIND, Queued, ScriptWindow, with_window};
use crate::{VectorcraftApp, menus, script_runs};

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

const DRAW: &str = "vc.run('shape.rectangle', {x:0,y:0,width:10,height:10});";

const FORM: &str = "var w = new Window('dialog', 'Make'); var name = w.add('edittext', undefined, 'first', {name: 'name'}); \
    var bold = w.add('checkbox', undefined, 'Bold'); bold.onClick = function () { name.text = 'clicked'; }; \
    w.add('button', undefined, 'OK'); w.add('button', undefined, 'Cancel');";

fn start(app: &mut VectorcraftApp, source: &str) {
    menus::run_ui_command(app, "ui.runScript", &json!({"source": source, "name": "w.js"})).unwrap().unwrap();
}

/// Polls the run until it ends, or until its ScriptUI dialog is open and it waits (true).
fn until_window(app: &mut VectorcraftApp) -> bool {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return false;
        }
        script_runs::poll(app);
        if is_open::<ScriptWindow>(app) && app.session.script_window().is_some() {
            return true;
        }
    }
    panic!("the script neither ended nor opened its dialog");
}

/// Sets the dialog's fields as `ui.dialog.set` does, then gives the event as `ui.dialog.confirm`
/// does.
fn give(app: &mut VectorcraftApp, event: Value) -> Result<Value, String> {
    let id = open_id(app, KIND);
    for field in ["event", "control", "value"] {
        let value = event.get(field).cloned().unwrap_or(Value::Null);
        with_host(app, |host, ctx| host.set_json_field(ctx, id, field, value)).unwrap()?;
    }
    script_window::confirm(app)
}

/// One pass of the dialog host, then the frame's pump, which gives the run the next event that
/// waits.
fn step(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    frame(app, events);
    pump(app);
}

/// Closes the question quitting asks with Cancel, as Escape does, without the frame's pump.
fn cancel_close_question(app: &mut VectorcraftApp) {
    let id = open_id(app, CLOSE_KIND);
    with_host(app, |host, ctx| host.cancel_by_id(ctx, id)).unwrap();
    with_host(app, |host, _| host.take::<CloseQuestion>());
}

fn typed(app: &VectorcraftApp, i: usize) -> Option<String> {
    with_window(app, |d| d.typed(i).map(str::to_string)).flatten()
}

fn type_text(app: &VectorcraftApp, i: usize, text: &str) {
    with_window(app, |d| d.type_text(i, text)).unwrap();
}

fn queued(app: &VectorcraftApp) -> Vec<Queued> {
    with_window(app, |d| d.queued().iter().cloned().collect()).unwrap_or_default()
}

fn title(app: &VectorcraftApp) -> String {
    with_window(app, |d| d.json_fields().unwrap()["title"].as_str().unwrap_or_default().to_string()).unwrap()
}

fn log(app: &VectorcraftApp) -> Value {
    app.session.script_report().unwrap()["log"].clone()
}

#[test]
fn the_dialog_takes_events_and_stays_open_while_its_handlers_run() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} var r = w.show(); vc.log([r, name.text, bold.value]);"));
    assert!(until_window(&mut app));
    assert_eq!(title(&app), "Make");
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "Bold"})).unwrap();
    assert!(is_open::<ScriptWindow>(&app), "the dialog stays open for the next wait");
    assert!(until_window(&mut app));
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "clicked", "the handler changed the field");
    assert!(give(&mut app, json!({"event": "click", "control": 99})).is_err());
    assert!(give(&mut app, json!({"event": "wave"})).is_err());
    give(&mut app, json!({"event": "change", "control": "name", "value": "Ann"})).unwrap();
    assert!(until_window(&mut app));
    step(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!until_window(&mut app), "Enter clicks OK, which closes the dialog");
    assert_eq!(log(&app), json!([[1, "Ann", true]]));
    assert!(!is_open::<ScriptWindow>(&app));
    assert_eq!(objects(&app), 1);
}

/// `control` takes a control's index written with a zero fraction and holds an integer. A fraction is an error, and the
/// script gets no event.
#[test]
fn a_control_index_can_have_a_zero_fraction() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let id = open_id(&app, KIND);
    with_host(&app, |host, ctx| host.set_json_field(ctx, id, "control", json!(2.0))).unwrap().unwrap();
    let held = |app: &VectorcraftApp| with_window(app, |d| d.json_fields().unwrap()["control"].clone());
    assert_eq!(held(&app), Some(json!(2)));
    for control in [json!(1.5), json!(-1), json!(true), json!([2])] {
        let refused = give(&mut app, json!({"event": "click", "control": control}));
        assert_eq!(refused.unwrap_err(), "`control` must be a control's index, name or text", "{control}");
        assert_eq!(held(&app), Some(json!(2)), "{control}");
    }
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "first");
    give(&mut app, json!({"event": "click", "control": 2.0})).unwrap();
    assert!(until_window(&mut app));
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "clicked", "control 2 is the Bold check box");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn text_still_in_a_field_reaches_the_script_before_a_click() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    let w = app.session.script_window().unwrap();
    with_window(&app, |d| {
        d.type_text(1, "Ann");
        let mut events = vec![UiEvent::Click(3)];
        d.commit_drafts(&w, &mut events).unwrap();
        assert_eq!(events, vec![UiEvent::Change(1, UiValue::Text("Ann".into())), UiEvent::Click(3)]);
        assert!(d.typed(1).is_none(), "the text is given once");
        for e in &events {
            d.queue(e);
        }
    })
    .unwrap();
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "the script takes the change and waits again");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([[1, "Ann"]]));
}

#[test]
fn escape_clicks_the_cancel_button_and_closes_a_dialog_without_one() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    step(&mut app, vec![key(egui::Key::Escape)]);
    assert!(!until_window(&mut app));
    // The next frame takes down the dialog's window.
    step(&mut app, Vec::new());
    assert!(!crate::dialogs::script_run::busy(&app), "the dialog Escape closed leaves nothing open");
    assert_eq!(log(&app), json!([2]));
    start(&mut app, "var w = new Window('dialog'); w.add('statictext', undefined, 'Hi'); vc.log(w.show());");
    assert!(until_window(&mut app));
    script_window::cancel(&mut app).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([0]));
}

#[test]
fn escape_keeps_the_dialog_open_until_the_script_closes_it() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('edittext', undefined, 'a'); w.onClose = function () { return false; }; vc.log(w.show());");
    assert!(until_window(&mut app));
    type_text(&app, 1, "typed");
    script_window::cancel(&mut app).unwrap();
    assert!(is_open::<ScriptWindow>(&app), "the dialog stays open");
    assert_eq!(queued(&app), vec![Queued::Cancel], "with the cancel, which has no button to click and closes, after the typed text");
    assert!(until_window(&mut app), "the script takes the text and waits again");
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "typed");
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "onClose kept the dialog open");
    assert!(queued(&app).is_empty());
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn escape_gives_the_typed_text_before_the_cancel_click() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'old'); var c = w.add('button', undefined, 'Cancel'); \
        c.onClick = function () { vc.log(e.text); w.close(2); }; vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    type_text(&app, 1, "typed");
    script_window::cancel(&mut app).unwrap();
    assert!(until_window(&mut app), "the script takes the text and waits again");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on Cancel closes the dialog");
    assert_eq!(log(&app), json!(["typed", 2]));
}

#[test]
fn a_second_dialog_replaces_the_first() {
    let mut app = app();
    start(
        &mut app,
        "var a = new Window('dialog', 'A'); a.add('edittext', undefined, 'x'); a.add('button', undefined, 'OK'); a.show(); \
        var b = new Window('dialog', 'B'); b.add('edittext', undefined, 'y'); b.add('button', undefined, 'OK'); vc.log([b.show(), b.children[0].text]);",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    type_text(&app, 1, "left over");
    assert!(until_window(&mut app));
    assert_eq!(title(&app), "B", "the second dialog's title");
    assert_eq!(typed(&app, 1), None, "without the first dialog's typed text");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "y"]]));
}

#[test]
fn a_dialog_function_after_show_opens_its_own_dialog() {
    let mut app = app();
    start(&mut app, &format!("{FORM} w.show(); alert('done');"));
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    for _ in 0..100 {
        script_runs::poll(&mut app);
        if is_open::<ScriptNotice>(&app) {
            break;
        }
    }
    assert!(is_open::<ScriptNotice>(&app), "the alert opens");
    assert!(!is_open::<ScriptWindow>(&app), "the dialog its show() ended is closed");
    assert!(app.session.script_dialog().is_some());
}

/// Polls the run until `open` finds the question it waits at.
fn until_open(app: &mut VectorcraftApp, open: impl Fn(&VectorcraftApp) -> bool) {
    for _ in 0..10_000 {
        script_runs::poll(app);
        if open(app) {
            return;
        }
        assert!(app.session.script_running(), "the run ended without its question");
    }
    panic!("the run's question did not open");
}

#[test]
fn an_alert_from_a_handler_opens_over_the_dialog_which_then_goes_on() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var b = w.add('button', undefined, 'Tell'); \
        b.onClick = function () { alert('told'); e.text += '!'; }; w.add('button', undefined, 'OK'); vc.log([w.show(), e.text]);",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    type_text(&app, 1, "typed");
    give(&mut app, json!({"event": "click", "control": "Tell"})).unwrap();
    assert!(until_window(&mut app), "the script takes the typed text first");
    step(&mut app, Vec::new());
    until_open(&mut app, is_open::<ScriptNotice>);
    assert!(is_open::<ScriptWindow>(&app), "the dialog stays open under the alert");
    assert!(app.session.script_window().is_none(), "the dialog takes no event while its handler waits");
    assert!(super::script_dialogs::confirm(&mut app, NOTICE_KIND));
    assert!(until_window(&mut app), "the dialog waits again once the handler has returned");
    assert!(!is_open::<ScriptNotice>(&app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "typed!"]]));
    assert!(!is_open::<ScriptWindow>(&app));
}

#[test]
fn the_color_picker_of_a_handler_opens_over_the_dialog() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var b = w.add('button', undefined, 'Pick'); var c = new RGBColor(); c.red = 255; \
        b.onClick = function () { b.text = 'red ' + app.showColorPicker(c).red; }; w.add('button', undefined, 'OK'); vc.log([w.show(), b.text]);",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "Pick"})).unwrap();
    until_open(&mut app, |app| color_picker::script_picker(app).is_some());
    assert!(is_open::<ScriptWindow>(&app), "the dialog stays open under the picker");
    let id = color_picker::script_picker(&app).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    assert!(with_host(&app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap());
    color_picker::pump(&mut app, &ctx);
    assert!(until_window(&mut app), "the dialog waits again");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "red 255"]]));
}

#[test]
fn stop_in_the_dialog_rolls_the_run_back() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} w.show(); vc.log('after');"));
    assert!(until_window(&mut app));
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
    assert_eq!(objects(&app), 0);
    assert_eq!(app.session.script_report().unwrap()["dialogs"][0]["answer"], "stop");
    assert!(!is_open::<ScriptWindow>(&app));
}

#[test]
fn quitting_while_the_dialog_waits_asks_and_cancel_shows_it_again() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    type_text(&app, 1, "typed");
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    cancel_close_question(&mut app);
    assert!(until_window(&mut app), "the dialog shows again");
    assert_eq!(typed(&app, 1).as_deref(), Some("typed"), "with the text typed in its field");
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(super::script_dialogs::confirm(&mut app, CLOSE_KIND));
    assert!(!app.session.script_running());
    assert_eq!(objects(&app), 0);
    assert!(!is_open::<ScriptWindow>(&app));
}

#[test]
fn quitting_while_a_handler_runs_keeps_the_events_still_queued() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} name.onChange = function () {{ name.text = name.text + '!'; }}; vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "change", "control": "name", "value": "Ann"})).unwrap();
    with_window(&app, |d| d.queue(&UiEvent::Click(3))).unwrap();
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    script_runs::poll(&mut app);
    cancel_close_question(&mut app);
    assert!(until_window(&mut app), "the dialog shows again");
    assert!(!queued(&app).is_empty(), "with the click still queued");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([[1, "Ann!"]]));
}

#[test]
fn a_question_open_over_the_dialog_keeps_its_queued_click_until_it_is_answered() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    with_window(&app, |d| d.queue(&UiEvent::Click(3))).unwrap();
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    for _ in 0..3 {
        pump(&mut app);
        script_runs::poll(&mut app);
    }
    assert!(matches!(queued(&app).as_slice(), [Queued::Click(_)]), "the click waits under the question");
    assert!(app.session.script_window().is_some(), "the run still waits at the dialog");
    cancel_close_question(&mut app);
    assert!(until_window(&mut app), "the dialog shows again");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([1]));
}

#[test]
fn a_click_from_ui_dialog_confirm_gives_the_typed_text_first() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    type_text(&app, 1, "typed");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(until_window(&mut app), "the script takes the text and waits again");
    assert_eq!(typed(&app, 1), None, "the text is given once");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([[1, "typed"]]));
}

#[test]
fn a_typed_text_the_script_refuses_keeps_every_field_and_queues_nothing() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('edittext', undefined, 'a'); w.add('edittext', undefined, 'b'); \
        w.add('button', undefined, 'OK'); w.add('button', undefined, 'Cancel'); vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    let long = "x".repeat(16 * 1024 + 1);
    type_text(&app, 1, &long);
    type_text(&app, 2, "fine");
    let kept = |app: &VectorcraftApp| {
        assert!(is_open::<ScriptWindow>(app), "the dialog stays open");
        assert_eq!(typed(app, 1).as_deref(), Some(long.as_str()), "the refused text stays in its field");
        assert_eq!(typed(app, 2).as_deref(), Some("fine"), "and so does the other one");
        assert!(queued(app).is_empty(), "nothing is queued");
    };
    assert!(give(&mut app, json!({"event": "click", "control": "OK"})).is_err(), "OK is an error");
    kept(&app);
    assert!(script_window::cancel(&mut app).is_err(), "Cancel is an error");
    kept(&app);
    let ctx = app.ui_ctx.clone().unwrap();
    for (method, params) in [("ui.dialog.cancel", json!({})), ("ui.dialog.set", json!({"fields": [], "action": "cancel"}))] {
        let (req, _) = ControlRequest::new(method, params);
        let Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("{method}: not done") };
        assert_eq!(r["ok"], false, "{method} answers with the error: {r}");
        kept(&app);
    }
    assert!(app.session.script_window().is_some(), "the script still waits");
    type_text(&app, 1, "a");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(until_window(&mut app), "the script takes the other text and waits again");
    assert_eq!(app.session.script_window().unwrap().nodes[2].text, "fine");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([1]));
}

#[test]
fn a_typed_text_the_script_refuses_stays_in_its_field_after_it_loses_the_focus() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('edittext', undefined, 'a'); w.add('button', undefined, 'OK'); vc.log(w.show());");
    assert!(until_window(&mut app));
    let long = "x".repeat(16 * 1024 + 1);
    with_window(&app, |d| {
        let mut events = vec![UiEvent::Change(1, UiValue::Text(long.clone())), UiEvent::Change(1, UiValue::Text("fine".into()))];
        assert!(d.keep_refused_texts(&mut events).is_some(), "the long text is an error");
        assert_eq!(events, vec![UiEvent::Change(1, UiValue::Text("fine".into()))], "a text the script takes is still given");
    })
    .unwrap();
    assert_eq!(typed(&app, 1).as_deref(), Some(long.as_str()), "the refused text goes back in its field");
    frame(&app, Vec::new());
    frame(&app, Vec::new());
    assert_eq!(typed(&app, 1).as_deref(), Some(long.as_str()), "and stays there while the field has no focus");
    assert!(app.session.script_window().is_some(), "the script still waits");
    assert!(give(&mut app, json!({"event": "click", "control": "OK"})).is_err(), "OK is an error until it is fixed");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

/// One pass of the dialog host with accessibility on, drawn as part of the window. → what the pass
/// gave.
fn access_frame(app: &mut VectorcraftApp) -> egui::FullOutput {
    let ctx = app.ui_ctx.clone().unwrap();
    ctx.enable_accesskit();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
    })
}

/// One pass of the dialog host with accessibility on. → the nodes it reports.
fn access_nodes(app: &mut VectorcraftApp) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
    access_frame(app).platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default()
}

/// The middle of the control `found`, called `what` when it is not there.
fn center(found: Option<&egui::accesskit::Node>, what: &str) -> egui::Pos2 {
    let b = found.and_then(egui::accesskit::Node::bounds).unwrap_or_else(|| panic!("no {what}"));
    egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5)
}

/// A click at `at`, one frame for each of its events.
fn click(app: &mut VectorcraftApp, at: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(app, vec![egui::Event::PointerMoved(at)]);
    step(app, vec![button(true)]);
    step(app, vec![button(false)]);
}

/// `onChange` of the first field takes more host calls than one frame of the run may make.
#[test]
fn a_field_keeps_the_focus_and_its_typing_while_another_field_s_handler_takes_frames() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var a = w.add('edittext', undefined, ''); var b = w.add('edittext', undefined, ''); \
         a.onChange = function () { for (var k = 0; k < 600; k++) vc.log(k); a.text += '!'; }; var r = w.show(); vc.log([r, a.text, b.text]);",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    // Each field is a text input named for screen readers with its editor, an unnamed one, inside it,
    // and the update lists them in no fixed order.
    let mut fields: Vec<egui::Pos2> = nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput && n.label() == Some("Text"))
        .map(|(_, n)| center(Some(n), "edit field"))
        .collect();
    fields.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert_eq!(fields.len(), 2);
    click(&mut app, fields[0]);
    step(&mut app, vec![egui::Event::Text("x".into())]);
    click(&mut app, fields[1]);
    script_runs::poll(&mut app);
    assert!(app.session.script_running() && app.session.script_window().is_none(), "the handler of the first field paused");
    step(&mut app, vec![egui::Event::Text("1".into())]);
    step(&mut app, vec![egui::Event::Text("2".into())]);
    let shown = |app: &VectorcraftApp, i: usize| with_window(app, |d| d.shown_text(i)).flatten();
    assert_eq!(shown(&app, 1).as_deref(), Some("x"), "the field shows the text its handler has");
    assert_eq!(typed(&app, 2).as_deref(), Some("12"));
    assert!(until_window(&mut app));
    assert_eq!(shown(&app, 1).as_deref(), Some("x!"), "the field shows what the handler left");
    give(&mut app, json!({"event": "close"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, "x!", "12"])));
}

#[test]
fn a_field_shows_its_queued_text_when_the_dialog_waits_again() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text, bold.value]);"));
    assert!(until_window(&mut app));
    with_window(&app, |d| {
        d.queue(&UiEvent::Click(2));
        d.queue(&UiEvent::Change(1, UiValue::Text("Ann".into())));
    })
    .unwrap();
    step(&mut app, Vec::new());
    assert!(until_window(&mut app));
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "clicked", "the click's handler ran");
    assert_eq!(queued(&app).len(), 1, "the change waits for its turn");
    assert_eq!(with_window(&app, |d| d.shown_text(1)).flatten().as_deref(), Some("Ann"), "the field shows it meanwhile");
    step(&mut app, Vec::new());
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "Ann", true]]));
}

/// A handler that takes more host calls than one frame of the run may make, so what the person does
/// next waits.
const SLOW: &str = "for (var k = 0; k < 600; k++) vc.log(k);";

#[test]
fn a_waiting_click_gives_the_script_only_the_text_typed_before_it() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, ''); var slow = w.add('button', undefined, 'Slow'); \
             var add = w.add('button', undefined, 'Add'); w.add('button', undefined, 'OK'); var names = []; \
             slow.onClick = function () {{ {SLOW} }}; add.onClick = function () {{ names.push(e.text); }}; var r = w.show(); vc.log([r, names, e.text]);"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Slow"})).unwrap();
    type_text(&app, 1, "Ann");
    with_window(&app, |d| d.take_events(vec![UiEvent::Click(3)])).unwrap();
    type_text(&app, 1, "Bob");
    assert!(until_window(&mut app), "the slow handler returned");
    pump(&mut app);
    assert!(until_window(&mut app), "the script took the first text");
    pump(&mut app);
    assert!(until_window(&mut app), "the script took the click");
    assert!(queued(&app).is_empty());
    assert_eq!(typed(&app, 1).as_deref(), Some("Bob"), "the text typed after the click stays in the field");
    assert_eq!(app.session.script_window().unwrap().nodes[1].text, "Ann");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([1, ["Ann"], "Bob"])));
}

/// The handler before the first click left the field disabled, and that click enables it again.
#[test]
fn a_text_refused_before_waiting_clicks_reaches_the_script_before_the_click_that_finds_its_field_enabled() {
    for since in [None, Some("Bob")] {
        let mut app = app();
        start(
            &mut app,
            &format!(
                "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var lock = w.add('button', undefined, 'Lock'); \
                 var free = w.add('button', undefined, 'Free'); var add = w.add('button', undefined, 'Add'); w.add('button', undefined, 'OK'); \
                 var names = []; lock.onClick = function () {{ {SLOW} e.enabled = false; }}; free.onClick = function () {{ e.enabled = true; }}; \
                 add.onClick = function () {{ names.push(e.text); }}; var r = w.show(); vc.log([r, names]);"
            ),
        );
        assert!(until_window(&mut app));
        give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
        type_text(&app, 1, "Ann");
        with_window(&app, |d| {
            d.take_events(vec![UiEvent::Click(3)]);
            d.take_events(vec![UiEvent::Click(4)]);
        })
        .unwrap();
        if let Some(text) = since {
            type_text(&app, 1, text);
        }
        // The refused text, the click on Free, the text again, then the click on Add.
        for left in [2, 1, 1, 0] {
            assert!(until_window(&mut app));
            pump(&mut app);
            assert_eq!(queued(&app).len(), left);
        }
        assert!(until_window(&mut app));
        assert_eq!(typed(&app, 1).as_deref(), since, "only a text typed since stays in the field");
        give(&mut app, json!({"event": "close"})).unwrap();
        run_to_end(&mut app);
        assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, ["Ann"]])));
    }
}

/// The click on Free enables both fields and disables Add, whose click waits behind it.
#[test]
fn texts_refused_before_a_waiting_click_that_is_refused_too_stay_in_their_fields() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var f = w.add('edittext', undefined, 'b'); \
             var lock = w.add('button', undefined, 'Lock'); var free = w.add('button', undefined, 'Free'); \
             var add = w.add('button', undefined, 'Add'); var added = 0; add.onClick = function () {{ added++; }}; \
             lock.onClick = function () {{ {SLOW} e.enabled = f.enabled = false; }}; \
             free.onClick = function () {{ e.enabled = f.enabled = true; add.enabled = false; }}; \
             var r = w.show(); vc.log([r, added, e.text, f.text]);"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
    type_text(&app, 1, "Ann");
    type_text(&app, 2, "Bob");
    with_window(&app, |d| {
        d.take_events(vec![UiEvent::Click(4)]);
        d.take_events(vec![UiEvent::Click(5)]);
    })
    .unwrap();
    // The two refused texts, the click on Free, then the click on Add, which is refused.
    for left in [3, 2, 1, 0] {
        assert!(until_window(&mut app));
        pump(&mut app);
        assert_eq!(queued(&app).len(), left);
    }
    assert!(until_window(&mut app));
    assert_eq!((typed(&app, 1).as_deref(), typed(&app, 2).as_deref()), (Some("Ann"), Some("Bob")));
    give(&mut app, json!({"event": "close"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, 0, "Ann", "Bob"])));
}

/// The script refuses the first text of the disabled field, the click on Free enables the field, and
/// the script takes the second text. A click then does not give the first text again.
#[test]
fn a_refused_text_does_not_come_back_after_a_later_text_of_its_field() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var lock = w.add('button', undefined, 'Lock'); \
             var free = w.add('button', undefined, 'Free'); w.add('button', undefined, 'OK'); var names = []; \
             e.onChange = function () {{ names.push(e.text); }}; lock.onClick = function () {{ {SLOW} e.enabled = false; }}; \
             free.onClick = function () {{ e.enabled = true; }}; var r = w.show(); vc.log([r, names, e.text]);"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
    with_window(&app, |d| {
        d.take_events(vec![UiEvent::Change(1, UiValue::Text("Ann".into()))]);
        d.take_events(vec![UiEvent::Click(3)]);
        d.take_events(vec![UiEvent::Change(1, UiValue::Text("Bob".into()))]);
    })
    .unwrap();
    // The refused text, the click on Free, then the later text.
    for left in [2, 1, 0] {
        assert!(until_window(&mut app));
        pump(&mut app);
        assert_eq!(queued(&app).len(), left);
        assert_eq!(typed(&app, 1), None, "the refused text does not go back in the field");
    }
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([1, ["Bob"], "Bob"])));
}

/// The person empties the field and types the text it showed again, then clicks Add. The Slow handler
/// and, when its click waits, Normalize's set the field to another text before that.
#[test]
fn a_text_typed_back_while_a_handler_runs_is_the_one_a_later_click_reads() {
    let ann = || UiEvent::Change(1, UiValue::Text("Ann".into()));
    for (before, shown) in [(Vec::new(), "a"), (vec![UiEvent::Click(3)], "a"), (vec![ann(), UiEvent::Click(3)], "Ann")] {
        let mut app = app();
        start(
            &mut app,
            &format!(
                "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var slow = w.add('button', undefined, 'Slow'); \
                 var normalize = w.add('button', undefined, 'Normalize'); var add = w.add('button', undefined, 'Add'); var names = []; \
                 slow.onClick = function () {{ {SLOW} e.text = 'Bob'; }}; normalize.onClick = function () {{ e.text = 'Bob'; }}; \
                 add.onClick = function () {{ names.push(e.text); }}; var r = w.show(); vc.log([r, names]);"
            ),
        );
        assert!(until_window(&mut app));
        step(&mut app, Vec::new());
        access_nodes(&mut app);
        let nodes = access_nodes(&mut app);
        let field = center(nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::TextInput), "edit field");
        let add = center(nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some("Add")), "Add button");
        let ids: Vec<u64> = app.session.script_window().unwrap().nodes.iter().map(|n| n.id).collect();
        give(&mut app, json!({"event": "click", "control": "Slow"})).unwrap();
        for e in &before {
            with_window(&app, |d| d.take_events(vec![e.clone()])).unwrap();
        }
        click(&mut app, field);
        step(&mut app, vec![egui::Event::Text("x".into())]);
        assert_ne!(typed(&app, 1), None, "the field takes typing while the handler runs");
        for _ in 0.."Annx".len() {
            step(&mut app, vec![key(egui::Key::Backspace)]);
        }
        step(&mut app, vec![egui::Event::Text(shown.into())]);
        assert_eq!(typed(&app, 1).as_deref(), Some(shown), "the field shows its text again");
        click(&mut app, add);
        let waiting = queued(&app);
        let last = [Queued::Change(ids[1], UiValue::Text(shown.into()), None), Queued::Click(ids[4])];
        assert_eq!(waiting[before.len()..], last, "the text waits before the click, after {before:?}");
        for left in (0..waiting.len()).rev() {
            assert!(until_window(&mut app));
            pump(&mut app);
            assert_eq!(queued(&app).len(), left);
        }
        assert!(until_window(&mut app));
        give(&mut app, json!({"event": "close"})).unwrap();
        run_to_end(&mut app);
        assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, [shown]])), "Add reads the typed text after {before:?}");
    }
}

/// Lock's handler left both fields disabled and Free's enabled them. The first field's handler sets the
/// second one, whose text is typed back to the one it showed.
#[test]
fn a_refused_text_that_matches_its_field_follows_the_one_whose_handler_changes_the_field() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var a = w.add('edittext', undefined, 'a'); var b = w.add('edittext', undefined, 'b'); \
             var lock = w.add('button', undefined, 'Lock'); var free = w.add('button', undefined, 'Free'); \
             var add = w.add('button', undefined, 'Add'); var read = []; a.onChange = function () {{ b.text = 'x'; }}; \
             lock.onClick = function () {{ {SLOW} a.enabled = b.enabled = false; }}; \
             free.onClick = function () {{ a.enabled = b.enabled = true; }}; \
             add.onClick = function () {{ read.push(a.text, b.text); }}; var r = w.show(); vc.log([r, read]);"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
    type_text(&app, 1, "Ann");
    type_text(&app, 2, "b");
    with_window(&app, |d| {
        d.take_events(vec![UiEvent::Click(4)]);
        d.take_events(vec![UiEvent::Click(5)]);
    })
    .unwrap();
    // The two refused texts, the click on Free, the two texts again, then the click on Add.
    for left in [3, 2, 1, 2, 1, 0] {
        assert!(until_window(&mut app));
        pump(&mut app);
        assert_eq!(queued(&app).len(), left);
    }
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "close"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, ["Ann", "b"]])));
}

#[test]
fn escape_in_a_field_while_a_handler_runs_gives_the_typed_text_before_the_cancel() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var slow = w.add('button', undefined, 'Slow'); \
             slow.onClick = function () {{ {SLOW} }}; w.show();"
        ),
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let at = center(nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::TextInput), "edit field");
    let field = app.session.script_window().unwrap().nodes[1].id;
    give(&mut app, json!({"event": "click", "control": "Slow"})).unwrap();
    click(&mut app, at);
    step(&mut app, vec![egui::Event::Text("Ann".into())]);
    let text = typed(&app, 1).expect("the field takes typing while the handler runs");
    assert_ne!(text, "a");
    step(&mut app, vec![key(egui::Key::Escape)]);
    let waiting = vec![Queued::Change(field, UiValue::Text(text), None), Queued::Cancel];
    assert_eq!(queued(&app), waiting, "the typed text, not the one from before the typing, then the cancel");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

/// Lock's handler left the field disabled, so its text goes to the script once Free's handler has
/// enabled it, before the cancel. The field's handler then disables the cancel button.
#[test]
fn a_waiting_cancel_after_a_refused_text_closes_the_dialog_whose_cancel_button_the_text_disabled() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var lock = w.add('button', undefined, 'Lock'); \
             var free = w.add('button', undefined, 'Free'); var c = w.add('button', undefined, 'Cancel'); w.cancelElement = c; \
             lock.onClick = function () {{ {SLOW} e.enabled = false; }}; free.onClick = function () {{ e.enabled = true; }}; \
             e.onChange = function () {{ c.enabled = false; }}; var r = w.show(); vc.log([r, e.text]);"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
    type_text(&app, 1, "Ann");
    with_window(&app, |d| d.take_events(vec![UiEvent::Click(3)])).unwrap();
    script_window::cancel(&mut app).unwrap();
    // The refused text, the click on Free, then the text again, which leaves the cancel waiting.
    for left in [2, 1, 1] {
        assert!(until_window(&mut app));
        pump(&mut app);
        assert_eq!(queued(&app).len(), left);
    }
    assert_eq!(queued(&app), [Queued::Cancel], "the cancel is not a click on the button the dialog had then");
    run_to_end(&mut app);
    assert_eq!(log(&app).as_array().unwrap().last(), Some(&json!([0, "Ann"])), "the close box closed the dialog");
}

#[test]
fn repeated_cancels_while_a_handler_runs_wait_as_one_after_the_typed_text() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var slow = w.add('button', undefined, 'Slow'); \
             var c = w.add('button', undefined, 'Cancel'); slow.onClick = function () {{ {SLOW} }}; \
             c.onClick = function () {{ if (confirm('Discard ' + e.text + '?')) w.close(2); }}; w.show();"
        ),
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let field = app.session.script_window().unwrap().nodes[1].id;
    give(&mut app, json!({"event": "click", "control": "Slow"})).unwrap();
    type_text(&app, 1, "typed");
    script_window::cancel(&mut app).unwrap();
    script_window::cancel(&mut app).unwrap();
    step(&mut app, vec![key(egui::Key::Escape)]);
    let waiting = vec![Queued::Change(field, UiValue::Text("typed".into()), None), Queued::Cancel];
    assert_eq!(queued(&app), waiting, "the text typed before the cancels, then one cancel");
    assert!(until_window(&mut app), "the slow handler returned");
    pump(&mut app);
    assert!(until_window(&mut app), "the script took the text");
    pump(&mut app);
    until_open(&mut app, is_open::<ScriptNotice>);
    assert_eq!(super::script_dialogs::fields(&app, NOTICE_KIND)["message"], "Discard typed?");
    super::script_dialogs::cancel(&mut app, NOTICE_KIND);
    assert!(until_window(&mut app), "No keeps the dialog open");
    pump(&mut app);
    assert!(queued(&app).is_empty() && app.session.script_window().is_some(), "the question is asked once");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn a_cancel_after_a_text_the_script_refuses_queues_nothing_while_a_handler_runs() {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var slow = w.add('button', undefined, 'Slow'); \
             slow.onClick = function () {{ {SLOW} }}; w.show();"
        ),
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Slow"})).unwrap();
    let long = "x".repeat(16 * 1024 + 1);
    type_text(&app, 1, &long);
    assert!(script_window::cancel(&mut app).is_err());
    assert!(queued(&app).is_empty());
    assert_eq!(typed(&app, 1), Some(long), "the text stays in its field");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn alerts_from_on_show_and_on_close_open_and_the_dialog_goes_on() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('button', undefined, 'OK'); w.onShow = function () { alert('in'); vc.log('shown'); }; \
         w.onClose = function () { alert('out'); vc.log('closing'); }; vc.log(w.show());",
    );
    until_open(&mut app, is_open::<ScriptNotice>);
    assert_eq!(super::script_dialogs::fields(&app, NOTICE_KIND)["message"], "in");
    assert!(super::script_dialogs::confirm(&mut app, NOTICE_KIND));
    assert!(until_window(&mut app), "the dialog waits once onShow has returned");
    give(&mut app, json!({"event": "close"})).unwrap();
    until_open(&mut app, is_open::<ScriptNotice>);
    assert_eq!(super::script_dialogs::fields(&app, NOTICE_KIND)["message"], "out");
    assert!(super::script_dialogs::confirm(&mut app, NOTICE_KIND));
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!(["shown", "closing", 0]));
    assert!(!is_open::<ScriptWindow>(&app));
}

/// A run whose dialog's Ask handler draws, then waits at `question` over the dialog.
fn asking_over_the_dialog(question: &str) -> VectorcraftApp {
    let mut app = app();
    start(
        &mut app,
        &format!(
            "var w = new Window('dialog'); var b = w.add('button', undefined, 'Ask'); \
             b.onClick = function () {{ {DRAW} {question}; }}; w.show(); vc.log('after');"
        ),
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "Ask"})).unwrap();
    app
}

#[test]
fn the_quit_question_over_an_alert_of_a_handler_shows_it_again_or_ends_the_run() {
    let mut app = asking_over_the_dialog("alert('told')");
    until_open(&mut app, is_open::<ScriptNotice>);
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    super::script_dialogs::cancel(&mut app, CLOSE_KIND);
    assert!(is_open::<ScriptNotice>(&app) && is_open::<ScriptWindow>(&app), "Cancel leaves the alert over the dialog");
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(super::script_dialogs::confirm(&mut app, CLOSE_KIND));
    assert!(!app.session.script_running());
    assert!(!is_open::<ScriptNotice>(&app) && !is_open::<ScriptWindow>(&app), "both close with the run");
    assert_eq!(objects(&app), 0);
}

#[test]
fn stopping_the_run_at_a_question_of_a_handler_closes_it_and_the_dialog() {
    let mut app = asking_over_the_dialog("app.showColorPicker(new RGBColor())");
    until_open(&mut app, |app| color_picker::script_picker(app).is_some());
    assert_eq!(app.run("script.stop", json!({})).unwrap()["stopped"], true);
    assert!(!until_window(&mut app));
    assert!(color_picker::script_picker(&app).is_none() && !is_open::<ScriptWindow>(&app));
    assert_eq!(objects(&app), 0);
    let mut app = asking_over_the_dialog("alert('told')");
    until_open(&mut app, is_open::<ScriptNotice>);
    assert_eq!(app.run("script.stop", json!({})).unwrap()["stopped"], true);
    assert!(!until_window(&mut app));
    assert!(!is_open::<ScriptNotice>(&app) && !is_open::<ScriptWindow>(&app));
    assert_eq!(objects(&app), 0);
}

#[test]
fn events_given_while_others_wait_keep_one_click_of_a_button_and_the_last_value_of_a_control() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var go = w.add('button', undefined, 'Go'); var s = w.add('slider', undefined, 0, 0, 10); \
         var c = w.add('checkbox', undefined, 'C'); var hits = []; go.onClick = function () { hits.push('go'); }; \
         s.onChange = function () { hits.push(s.value); }; c.onClick = function () { hits.push(c.value); }; vc.log([w.show(), hits]);",
    );
    assert!(until_window(&mut app));
    with_window(&app, |d| {
        for e in [
            UiEvent::Click(1),
            UiEvent::Click(1),
            UiEvent::Change(2, UiValue::Number(4.0)),
            UiEvent::Change(2, UiValue::Number(7.0)),
            UiEvent::Click(3),
            UiEvent::Click(3),
            UiEvent::Close,
        ] {
            d.queue(&e);
        }
        assert_eq!(d.queued().len(), 5, "{:?}", d.queued());
    })
    .unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app), json!([[0, ["go", 7, true, false]]]));
}

#[test]
fn a_text_typed_after_a_queued_text_of_its_field_is_the_one_the_script_keeps() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    with_window(&app, |d| {
        d.queue(&UiEvent::Click(2));
        d.queue(&UiEvent::Change(1, UiValue::Text("Ann".into())));
        d.type_text(1, "abc");
    })
    .unwrap();
    step(&mut app, Vec::new());
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    assert!(until_window(&mut app));
    assert!(queued(&app).is_empty(), "the older text no longer waits");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    run_to_end(&mut app);
    assert_eq!(log(&app), json!([[1, "abc"]]));
}

#[test]
fn a_queued_text_the_script_refuses_does_not_replace_the_text_typed_since() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var lock = w.add('button', undefined, 'Lock'); \
         lock.onClick = function () { e.enabled = false; }; w.show();",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Lock"})).unwrap();
    with_window(&app, |d| {
        d.queue(&UiEvent::Change(1, UiValue::Text("Ann".into())));
        d.type_text(1, "Anna B");
    })
    .unwrap();
    assert!(until_window(&mut app), "the handler disabled the field");
    pump(&mut app);
    assert!(queued(&app).is_empty(), "the change was refused");
    assert_eq!(typed(&app, 1).as_deref(), Some("Anna B"));
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn a_typed_text_the_script_refuses_stays_in_its_field_when_a_click_on_a_button_takes_the_focus() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('edittext', undefined, 'a'); w.add('button', undefined, 'OK'); vc.log(w.show());");
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let field = center(nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::TextInput), "edit field");
    let ok = center(nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some("OK")), "OK button");
    click(&mut app, field);
    let long = "x".repeat(16 * 1024 + 1);
    step(&mut app, vec![egui::Event::Text(long.clone())]);
    let typed_now = typed(&app, 1).expect("the typed text is kept while the field has the focus");
    assert!(typed_now.len() > 16 * 1024 && typed_now.contains(&long), "the field holds the long text");
    click(&mut app, ok);
    step(&mut app, Vec::new());
    assert!(is_open::<ScriptWindow>(&app), "the dialog stays open");
    assert_eq!(typed(&app, 1), Some(typed_now), "the refused text stays in its field");
    assert!(queued(&app).is_empty(), "nothing is queued");
    assert!(app.ui.status.contains("16 KiB"), "the error is in the status bar: {}", app.ui.status);
    assert!(app.session.script_window().is_some(), "the script still waits");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn screen_readers_read_a_group_by_its_name() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var g = w.add('group', undefined, {name: 'opts'}); g.add('checkbox', undefined, 'Bold'); vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let group = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Group && n.label() == Some("opts"));
    let (group, _) = group.unwrap_or_else(|| panic!("the group is in the accessibility tree"));
    let bold = nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::CheckBox && n.label() == Some("Bold"));
    let (bold, _) = bold.unwrap_or_else(|| panic!("no Bold check box"));
    let parent_of = |id: egui::accesskit::NodeId| nodes.iter().find(|(_, n)| n.children().contains(&id)).map(|(p, _)| *p);
    let mut at = Some(*bold);
    let mut inside = false;
    for _ in 0..16 {
        at = at.and_then(parent_of);
        if at == Some(*group) {
            inside = true;
            break;
        }
    }
    assert!(inside, "the check box is inside the group in the accessibility tree");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn an_edit_field_takes_at_most_its_draft_limit_while_it_is_typed() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('edittext', undefined, ''); w.add('button', undefined, 'OK'); vc.log(w.show());");
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let b = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::TextInput).and_then(egui::accesskit::Node::bounds);
    let b = b.unwrap_or_else(|| panic!("no edit field"));
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    step(&mut app, vec![egui::Event::Paste("x".repeat(script_window::DRAFT_CHARS + 100))]);
    let typed_now = typed(&app, 1).expect("the pasted text is kept while the field has the focus");
    assert_eq!(typed_now.chars().count(), script_window::DRAFT_CHARS, "the draft stops at its limit");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn a_queued_click_reaches_its_button_after_a_handler_adds_a_control_before_it() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var p = w.add('panel'); var e = w.add('edittext', undefined, 'a'); w.add('button', undefined, 'OK'); \
        e.onChange = function () { p.add('statictext', undefined, 'Added'); }; vc.log([w.show(), e.text]);",
    );
    assert!(until_window(&mut app));
    type_text(&app, 2, "typed");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(until_window(&mut app), "the script takes the text and waits again");
    assert_eq!(app.session.script_window().unwrap().nodes[4].text, "OK", "the handler added a control before OK");
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog");
    assert_eq!(log(&app), json!([[1, "typed"]]));
}

/// Polls the run until the question about its growth opens.
fn until_growth(app: &mut VectorcraftApp) {
    for _ in 0..10_000 {
        if is_open::<GrowthQuestion>(app) {
            return;
        }
        assert!(app.session.script_running(), "the run asks about its growth");
        script_runs::poll(app);
    }
    panic!("the run did not ask about its growth");
}

#[test]
fn a_run_waiting_at_its_dialog_asks_for_no_frames() {
    // The end of the first scan of the installed fonts asks for a frame.
    vectorcraft_text::FontDb::global().wait_for_installed();
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let mut delay = std::time::Duration::ZERO;
    for _ in 0..5 {
        let out = crate::testing::part_frame(&mut app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, |app, ui| app.tick(ui.ctx()));
        delay = out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay);
        if delay == std::time::Duration::MAX {
            break;
        }
    }
    assert_eq!(delay, std::time::Duration::MAX, "the app idles until the person answers");
    assert!(app.session.script_window().is_some(), "the run still waits at its dialog");
}

#[test]
fn a_control_request_while_a_run_waits_at_its_dialog_asks_for_the_next_frame() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = app().with_control(rx);
    start(&mut app, &format!("{FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let drain = |app: &mut VectorcraftApp| {
        let out = crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, |app, ui| app.run_control(ui.ctx()));
        out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
    };
    // A new context asks for a frame or two of its own first.
    let mut settled = false;
    for _ in 0..10 {
        if !drain(&mut app).is_zero() {
            settled = true;
            break;
        }
    }
    assert!(settled, "nothing asks for a frame while the run waits");
    // What MCP's `answer_dialog` sends, which a later pass gives the run.
    let (req, _reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
    tx.send(req).unwrap();
    let delay = drain(&mut app);
    assert!(delay.is_zero(), "the answer is taken in the next frame: {delay:?}");
}

#[test]
fn a_pass_that_gives_the_dialog_s_queued_event_asks_for_the_next_frame() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    // One pass of the frame's pump, which gives the run the dialog's next queued event.
    let pass = |app: &mut VectorcraftApp| {
        let out = crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, |app, _| script_window::pump(app));
        out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
    };
    let mut settled = false;
    for _ in 0..40 {
        if !pass(&mut app).is_zero() {
            settled = true;
            break;
        }
    }
    assert!(settled, "the pump stops asking for the very next frame while nothing waits in the dialog");
    // A click on Bold that waited in line behind a typed text.
    with_window(&app, |d| d.queue(&UiEvent::Click(2))).unwrap();
    assert!(pass(&mut app).is_zero(), "the run the click let go on asks for its next slice");
    assert!(app.session.script_window().is_none(), "the run took the click and has not waited again yet");
}

#[test]
fn a_queued_list_choice_is_not_given_after_a_handler_changed_the_list() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['a', 'b']); var swap = w.add('button', undefined, 'Swap'); \
        w.add('button', undefined, 'OK'); swap.onClick = function () { l.removeAll(); l.add('item', 'x'); l.add('item', 'y'); }; \
        vc.log([w.show(), String(l.selection)]);",
    );
    assert!(until_window(&mut app));
    // A click on Swap, then a choice in the list as it was before Swap's handler ran, both given
    // in one frame. Swap puts back items with other texts.
    with_window(&app, |d| {
        d.queue(&UiEvent::Click(2));
        d.queue(&UiEvent::Change(1, UiValue::Index(Some(1))));
    })
    .unwrap();
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "the script takes the click and waits again");
    assert_eq!(app.session.script_window().unwrap().nodes[1].items, ["x", "y"]);
    step(&mut app, Vec::new());
    assert!(queued(&app).is_empty(), "the choice left the line");
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "null"]]), "the choice for the old items was not given");
}

#[test]
fn a_queued_list_choice_is_given_while_its_list_is_unchanged() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['a', 'b']); w.add('button', undefined, 'OK'); \
        vc.log([w.show(), String(l.selection)]);",
    );
    assert!(until_window(&mut app));
    with_window(&app, |d| d.queue(&UiEvent::Change(1, UiValue::Index(Some(1))))).unwrap();
    step(&mut app, Vec::new());
    assert!(queued(&app).is_empty(), "the choice left the line");
    assert!(until_window(&mut app), "the script takes the choice and waits again");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "b"]]), "the choice for the same items was given");
}

#[test]
fn continue_on_the_growth_question_shows_the_dialog_again_with_its_queued_click_and_typed_text() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var g = w.add('button', undefined, 'Grow'); \
        w.add('button', undefined, 'OK'); g.onClick = function () { vc.run('shape.rectangle', {x:0,y:0,width:10,height:10}); \
        for (var k = 0; k < 17; k++) { vc.run('select.all'); vc.run('edit.duplicate'); } }; vc.log([w.show(), e.text]);",
    );
    assert!(until_window(&mut app));
    let ids: Vec<u64> = app.session.script_window().unwrap().nodes.iter().map(|n| n.id).collect();
    give(&mut app, json!({"event": "click", "control": "Grow"})).unwrap();
    type_text(&app, 1, "typed");
    with_window(&app, |d| d.take_events(vec![UiEvent::Click(3)])).unwrap();
    until_growth(&mut app);
    assert!(is_open::<ScriptWindow>(&app), "the question opens over the dialog");
    assert_eq!(with_window(&app, |d| d.shown_text(1)).flatten().as_deref(), Some("typed"), "the field shows the text under the question");
    // Enter goes to the question over the dialog, whose default is Continue, and clicks nothing
    // in the dialog under it.
    frame(&app, Vec::new());
    frame(&app, vec![key(egui::Key::Enter)]);
    assert!(!is_open::<GrowthQuestion>(&app), "Enter answers the question");
    let waiting = vec![Queued::Change(ids[1], UiValue::Text("typed".into()), None), Queued::Click(ids[3])];
    assert_eq!(queued(&app), waiting, "the text waits before the click, and the dialog under it takes no click from Enter");
    pump(&mut app);
    assert!(is_open::<ScriptWindow>(&app), "Continue shows the dialog again");
    // The run waits at its dialog again, takes the typed text, then the queued click on OK.
    run_to_end(&mut app);
    assert_eq!(log(&app), json!([[1, "typed"]]));
}

/// Takes the run through the events its dialog has queued, one wait at a time, to its end.
fn run_to_end(app: &mut VectorcraftApp) {
    for _ in 0..8 {
        if !until_window(app) {
            return;
        }
        step(app, Vec::new());
    }
    panic!("the run did not end with the events its dialog had queued");
}

#[test]
fn a_typed_text_stays_with_its_field_after_a_handler_adds_a_control_before_it_and_the_run_grows() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var p = w.add('panel'); var e = w.add('edittext', undefined, 'a'); \
        var g = w.add('button', undefined, 'Grow'); w.add('button', undefined, 'OK'); g.onClick = function () { \
        p.add('statictext', undefined, 'Added'); vc.run('shape.rectangle', {x:0,y:0,width:10,height:10}); \
        for (var k = 0; k < 17; k++) { vc.run('select.all'); vc.run('edit.duplicate'); } }; vc.log([w.show(), e.text]);",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "Grow"})).unwrap();
    type_text(&app, 2, "typed");
    with_window(&app, |d| d.take_events(vec![UiEvent::Click(4)])).unwrap();
    step(&mut app, Vec::new());
    until_growth(&mut app);
    assert!(super::script_dialogs::confirm(&mut app, GROWTH_KIND));
    assert!(until_window(&mut app), "the script waits at its dialog again");
    let w = app.session.script_window().unwrap();
    assert_eq!(w.nodes[2].text, "Added", "the handler added a control before the edit field");
    // The question opened inside Grow's handler, so the typed text waited for the handler's end.
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "the script takes the typed text and waits again");
    let w = app.session.script_window().unwrap();
    assert_eq!((w.nodes[3].kind, w.nodes[3].text.as_str()), (UiKind::EditText, "typed"), "the typed text reached its field, now one place later");
    run_to_end(&mut app);
    assert_eq!(log(&app), json!([[1, "typed"]]));
}

#[test]
fn queued_clicks_reach_their_buttons_after_a_handler_removes_a_control_before_them() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var g = w.add('group'); var x = g.add('button', undefined, 'x'); var y = g.add('button', undefined, 'y'); \
         var z = g.add('button', undefined, 'z'); var hit = []; x.onClick = function () { hit.push('x'); g.remove(x); }; \
         y.onClick = function () { hit.push('y'); }; z.onClick = function () { hit.push('z'); }; vc.log([w.show(), hit]);",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "x"})).unwrap();
    with_window(&app, |d| {
        d.queue(&UiEvent::Click(2));
        d.queue(&UiEvent::Click(3));
    })
    .unwrap();
    assert!(until_window(&mut app), "the script runs x's handler and waits again");
    assert_eq!(app.session.script_window().unwrap().nodes[2].text, "y", "the handler removed x");
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "the script runs y's handler and waits again");
    assert!(queued(&app).is_empty(), "nothing is left queued");
    give(&mut app, json!({"event": "close"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[0, ["x", "y"]]]), "the click on the removed x is dropped and the click on y reaches y");
}

#[test]
fn a_click_from_ui_dialog_confirm_waits_behind_the_events_still_queued() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var g = w.add('group'); var x = g.add('button', undefined, 'x'); var y = g.add('button', undefined, 'y'); \
         var hit = []; x.onClick = function () { hit.push('x'); }; y.onClick = function () { hit.push('y'); w.close(); }; \
         vc.log([w.show(), hit]);",
    );
    assert!(until_window(&mut app));
    let ids: Vec<u64> = app.session.script_window().unwrap().nodes.iter().map(|n| n.id).collect();
    with_window(&app, |d| d.queue(&UiEvent::Click(2))).unwrap();
    give(&mut app, json!({"event": "click", "control": "y"})).unwrap();
    assert_eq!(queued(&app), vec![Queued::Click(ids[2]), Queued::Click(ids[3])], "the confirmed click goes after the queued one");
    run_to_end(&mut app);
    assert_eq!(log(&app)[0][1], json!(["x", "y"]), "the handlers ran in the order the clicks were made");
}

#[test]
fn a_queued_list_change_is_dropped_after_a_handler_removes_an_item() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var rm = w.add('button', undefined, 'Remove'); var l = w.add('listbox', undefined, ['a', 'b', 'c']); \
         rm.onClick = function () { l.remove(0); }; vc.log([w.show(), l.selection === null]);",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Remove"})).unwrap();
    with_window(&app, |d| d.queue(&UiEvent::Change(2, UiValue::Index(Some(1))))).unwrap();
    assert!(until_window(&mut app), "the script runs the handler and waits again");
    step(&mut app, Vec::new());
    assert!(queued(&app).is_empty(), "the change is dropped");
    assert_eq!(app.session.script_window().unwrap().nodes[2].selection, None);
    give(&mut app, json!({"event": "close"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[0, true]]));
}

#[test]
fn a_queued_list_change_is_dropped_after_a_handler_replaces_the_item_with_one_of_the_same_text() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var rm = w.add('button', undefined, 'Replace'); var l = w.add('listbox', undefined, ['a', 'b', 'c']); \
         rm.onClick = function () { l.remove(2); l.add('item', 'c'); }; vc.log([w.show(), l.selection === null]);",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Replace"})).unwrap();
    with_window(&app, |d| d.queue(&UiEvent::Change(2, UiValue::Index(Some(2))))).unwrap();
    assert!(until_window(&mut app), "the script runs the handler and waits again");
    step(&mut app, Vec::new());
    assert!(queued(&app).is_empty(), "the change chose the item that was replaced, so it is dropped");
    assert_eq!(app.session.script_window().unwrap().nodes[2].selection, None);
    give(&mut app, json!({"event": "close"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[0, true]]));
}

#[test]
fn cancel_on_the_quit_question_does_not_show_a_dialog_whose_show_ended() {
    let mut app = app();
    start(
        &mut app,
        "var a = new Window('dialog', 'A'); a.add('button', undefined, 'OK'); a.show(); \
        var b = new Window('dialog', 'B'); b.add('button', undefined, 'OK'); vc.log(b.show());",
    );
    assert!(until_window(&mut app));
    let first = app.session.script_window().unwrap().shown;
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    app.session.script_window_answer(UiEvent::Click(1)).unwrap();
    for _ in 0..10_000 {
        if app.session.script_window().is_some_and(|w| w.shown != first) {
            break;
        }
        script_runs::poll(&mut app);
    }
    assert_eq!(app.session.script_window().map(|w| w.title().to_string()), Some("B".to_string()), "the run waits at the second show()");
    crate::dialogs::script_run::settle_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    let open = with_host(&app, |host, _| host.open_dialogs()).unwrap();
    let question = open.iter().find(|d| d.key.as_deref() == Some(CLOSE_KIND)).unwrap();
    assert_eq!(question.parent, None, "the first dialog is forgotten");
    assert!(!is_open::<ScriptWindow>(&app));
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn ui_dialog_confirm_takes_a_whole_float_as_a_list_index_and_refuses_a_fraction() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var l = w.add('dropdownlist', undefined, ['a', 'b'], {name: 'pick'}); w.add('button', undefined, 'OK'); \
         vc.log([w.show(), l.selection.text]);",
    );
    assert!(until_window(&mut app));
    assert!(give(&mut app, json!({"event": "change", "control": "pick", "value": 1.5})).is_err());
    give(&mut app, json!({"event": "change", "control": "pick", "value": 1.0})).unwrap();
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "b"]]));
}

#[test]
fn ui_dialog_set_with_an_action_gives_the_event() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    let run = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let (req, _) = ControlRequest::new(method, params);
        let Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("{method}: not done") };
        r
    };
    let fields = json!({"fields": [{"field": "event", "value": "change"}, {"field": "control", "value": "name"}, {"field": "value", "value": "Ann"}], "action": "confirm"});
    let r = run(&mut app, "ui.dialog.set", fields);
    assert_eq!(r["ok"], true, "{r}");
    // A set with an `action` replies `{dialog, result}`: the dialog as the set left it, and the answer's result.
    assert!(r["result"]["dialog"]["fields"].is_object(), "{r}");
    assert!(r["result"].get("result").is_some(), "{r}");
    assert!(until_window(&mut app));
    let r = run(&mut app, "ui.dialog.set", json!({"field": "title", "value": "x"}));
    assert_eq!(r["ok"], false, "the title is read only: {r}");
    let r = run(&mut app, "ui.dialog.set", json!({"field": "event", "value": "click", "action": "wave"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(with_window(&app, |d| d.json_fields().unwrap()["event"].clone()), Some(Value::Null), "a refused action sets no field");
    run(&mut app, "ui.dialog.set", json!({"fields": [{"field": "event", "value": "click"}, {"field": "control", "value": "OK"}]}));
    let r = run(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "Ann"]]));
}

#[test]
fn an_unnamed_edit_field_is_called_by_the_static_text_before_it() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var g = w.add('group'); g.add('statictext', undefined, 'Width:'); g.add('edittext', undefined, '5'); \
         w.add('edittext', undefined, 'x', {name: 'height'}); w.add('edittext', undefined, 'y'); \
         var h = w.add('statictext', undefined, 'Secret'); h.visible = false; w.add('edittext', undefined, 'z'); \
         w.add('statictext', undefined, 'Account'); w.add('edittext', undefined, 'a', {name: 'user'}); w.add('button', undefined, 'OK'); w.show();",
    );
    assert!(until_window(&mut app));
    let w = app.session.script_window().unwrap();
    let name = |i: usize| script_window::screen_reader_name(&w.nodes[i], &script_window::prompt_of(&w, i));
    assert_eq!(name(3), "Width:", "the static text before it in its group");
    assert_eq!(name(4), "height", "the name the script gave it");
    assert_eq!(name(5), "Text", "the control before it is no static text, and the script gave it no name");
    assert_eq!(name(7), "Text", "a hidden static text is no prompt");
    assert_eq!(name(9), "Account", "the visible text before it goes before the name the script gave");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn a_title_a_handler_changes_and_a_list_box_reach_the_dialog() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog', 'First'); w.add('statictext', undefined, 'Fruit:'); var l = w.add('listbox', undefined, ['apple', 'pear']); \
         l.selection = 1; w.add('statictext', undefined, 'Size:'); w.add('dropdownlist', undefined, ['small', 'large']); \
         var b = w.add('button', undefined, 'Rename'); b.onClick = function () { w.text = 'Renamed'; }; \
         w.add('button', undefined, 'OK'); w.show();",
    );
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "Rename"})).unwrap();
    assert!(until_window(&mut app));
    assert_eq!(title(&app), "Renamed", "the heading follows the handler's title");
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let list = nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::ListBox && n.label() == Some("Fruit:"));
    assert!(list, "screen readers read the list box by its prompt");
    let pear = nodes.iter().any(|(_, n)| n.label() == Some("pear") && n.is_selected() == Some(true));
    assert!(pear, "with its selected item");
    let drop = nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::ComboBox && n.label() == Some("Size:"));
    assert!(drop, "screen readers read the drop-down list by its prompt");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn an_arrow_key_and_a_click_in_a_list_box_give_the_script_the_change() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['apple', 'pear', 'plum']); l.selection = 0; \
         var picked = []; l.onChange = function () { picked.push(l.selection.index); }; \
         w.add('button', undefined, 'OK'); vc.log([w.show(), picked]);",
    );
    assert!(until_window(&mut app));
    let mut on_list = false;
    for _ in 0..8 {
        step(&mut app, vec![key(egui::Key::Tab)]);
        let out = access_frame(&mut app);
        on_list = out.platform_output.accesskit_update.is_some_and(|u| {
            u.nodes.iter().any(|(id, n)| *id == u.focus && matches!(n.role(), egui::accesskit::Role::ListBox | egui::accesskit::Role::ListItem))
        });
        if on_list {
            break;
        }
    }
    assert!(on_list, "Tab puts the focus on the list box");
    step(&mut app, vec![key(egui::Key::ArrowDown)]);
    assert!(until_window(&mut app), "the change handler runs and the dialog waits again");
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let bounds = |role: egui::accesskit::Role, label: Option<&str>| {
        nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == role && (label.is_none() || n.label() == label))
            .and_then(egui::accesskit::Node::bounds)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}"))
    };
    let (list, ok) = (bounds(egui::accesskit::Role::ListBox, None), bounds(egui::accesskit::Role::Button, Some("OK")));
    assert!(list.y1 <= ok.y0, "the list box ends above the OK button below it: {list:?} {ok:?}");
    let b = bounds(egui::accesskit::Role::ListItem, Some("apple"));
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, ((b.y0 + b.y1) * 0.5) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    assert!(until_window(&mut app), "the change handler runs again");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, [1, 0]]]), "the arrow key picked pear, the click picked apple, and the script was told each time");
}

#[test]
fn a_click_on_a_list_box_row_gives_the_list_the_keyboard_focus() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['apple', 'pear', 'plum']); l.selection = 0; \
         var picked = []; l.onChange = function () { picked.push(l.selection.index); }; \
         w.add('button', undefined, 'OK'); vc.log([w.show(), picked]);",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let b = nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == egui::accesskit::Role::ListItem && n.label() == Some("pear"))
        .and_then(egui::accesskit::Node::bounds)
        .unwrap_or_else(|| panic!("no pear row"));
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, ((b.y0 + b.y1) * 0.5) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    assert!(until_window(&mut app), "the change handler runs");
    step(&mut app, vec![key(egui::Key::ArrowDown)]);
    assert!(until_window(&mut app), "the change handler runs again");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, [1, 2]]]), "the click picked pear, and the arrow key went on from it to plum");
}

#[test]
fn controls_are_drawn_at_the_size_the_script_gave_them() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('button', undefined, 'Wide').preferredSize = [240, 60]; var e = w.add('edittext', undefined, 'a'); \
         e.preferredSize = [200, -1]; w.add('checkbox', undefined, 'Remember the size'); w.add('button', undefined, 'OK'); vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let bounds = |role: egui::accesskit::Role, label: Option<&str>| {
        nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == role && (label.is_none() || n.label() == label))
            .and_then(egui::accesskit::Node::bounds)
            .unwrap_or_else(|| panic!("no {role:?} {label:?}"))
    };
    let w = app.session.script_window().unwrap();
    // The field is the text input named for screen readers; the editor inside its padding is a text
    // input too, and the update lists the two in no fixed order.
    let (wide, ok, field) = (
        bounds(egui::accesskit::Role::Button, Some("Wide")),
        bounds(egui::accesskit::Role::Button, Some("OK")),
        bounds(egui::accesskit::Role::TextInput, Some("Text")),
    );
    assert!(wide.width() > ok.width() && wide.height() > ok.height(), "the wide button is larger than OK: {wide:?} {ok:?}");
    assert!((wide.width() - f64::from(w.nodes[1].rect.w)).abs() < 1.0, "the wide button is as wide as its preferred size: {wide:?}");
    assert!((field.width() - f64::from(w.nodes[2].rect.w)).abs() < 1.0, "the field is as wide as its preferred size: {field:?}");
    let (check, caption) = (bounds(egui::accesskit::Role::CheckBox, None), bounds(egui::accesskit::Role::Label, Some("Remember the size")));
    assert!(
        caption.x0 >= check.x1 && caption.y0 < check.y1 && caption.y1 > check.y0,
        "the check box shows its text after the box: {check:?} {caption:?}"
    );
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn the_run_asks_its_question_over_the_dialog_only_while_no_popup_is_open_over_it() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('statictext', undefined, 'Size:'); w.add('dropdownlist', undefined, ['small', 'large']); \
         w.add('button', undefined, 'OK'); vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    assert!(crate::dialogs::script_run::can_ask(&app), "the question can open over the dialog alone");
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let b = nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == egui::accesskit::Role::ComboBox && n.label() == Some("Size:"))
        .and_then(egui::accesskit::Node::bounds)
        .unwrap_or_else(|| panic!("no drop-down list"));
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, ((b.y0 + b.y1) * 0.5) as f32);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    step(&mut app, Vec::new());
    assert!(script_window::is_top(&app), "no dialog is open over it");
    assert!(!crate::dialogs::script_run::can_ask(&app), "the drop-down list's popup is open over the dialog");
    step(&mut app, vec![key(egui::Key::Escape)]);
    step(&mut app, Vec::new());
    assert!(crate::dialogs::script_run::can_ask(&app), "the popup closed");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn queued_events_wait_while_the_quit_question_is_open_over_the_dialog() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    with_window(&app, |d| d.queue(&UiEvent::Click(3))).unwrap();
    crate::dialogs::script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    for _ in 0..4 {
        step(&mut app, Vec::new());
        script_runs::poll(&mut app);
    }
    assert!(app.session.script_running(), "the run waits while the question is open");
    assert_eq!(queued(&app).len(), 1, "the click stays queued");
    cancel_close_question(&mut app);
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued click on OK closes the dialog once the question is answered");
    assert_eq!(log(&app), json!([[1, "first"]]));
}

#[test]
fn ui_dialog_requests_on_the_script_dialog_are_checked_as_on_other_dialogs() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    let ctx = app.ui_ctx.clone().unwrap();
    let run = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let (req, _) = ControlRequest::new(method, params);
        let Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("{method}: not done") };
        r
    };
    run(&mut app, "ui.dialog.set", json!({"field": "event", "value": "close"}));
    // Confirm and cancel take only the dialog, and give nothing when asked with more.
    let r = run(&mut app, "ui.dialog.confirm", json!({"field": "event", "value": "click"}));
    assert_eq!(r["ok"], false, "{r}");
    let r = run(&mut app, "ui.dialog.cancel", json!({"value": 1}));
    assert_eq!(r["ok"], false, "{r}");
    // A set names a field, or an action.
    let r = run(&mut app, "ui.dialog.set", json!({}));
    assert_eq!(r["ok"], false, "{r}");
    assert!(app.session.script_window().is_some(), "the refused requests gave the script nothing");
    // A set answers with the dialog it set.
    let r = run(&mut app, "ui.dialog.set", json!({"field": "event", "value": "close"}));
    assert_eq!(r["result"]["key"], KIND, "{r}");
    assert_eq!(r["result"]["fields"]["event"], "close", "{r}");
    // A dialog open over it takes its answer first.
    crate::dialogs::script_run::ask_to_close(&mut app);
    let id = open_id(&app, KIND).value().to_string();
    let r = run(&mut app, "ui.dialog.confirm", json!({"dialog": id}));
    assert_eq!(r["ok"], false, "{r}");
    let r = run(&mut app, "ui.dialog.set", json!({"dialog": id, "action": "confirm"}));
    assert_eq!(r["ok"], false, "{r}");
    // Cancel waits for that answer too.
    let r = run(&mut app, "ui.dialog.cancel", json!({"dialog": id}));
    assert_eq!(r["ok"], false, "{r}");
    let r = run(&mut app, "ui.dialog.set", json!({"dialog": id, "action": "cancel"}));
    assert_eq!(r["ok"], false, "{r}");
    assert!(queued(&app).is_empty(), "the refused cancels queued nothing");
    assert!(is_open::<CloseQuestion>(&app), "the question stays open");
    assert!(app.session.script_window().is_some(), "the script still waits at its dialog");
    cancel_close_question(&mut app);
    let r = run(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(r["ok"], true, "{r}");
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[0, "first"]]));
}

#[test]
fn a_cancel_after_a_typed_text_clicks_the_cancel_button_the_dialog_has_when_its_turn_comes() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var e = w.add('edittext', undefined, 'a'); var c = w.add('button', undefined, 'Cancel'); \
         e.onChange = function () { c.enabled = false; }; vc.log([w.show(), e.text]);",
    );
    assert!(until_window(&mut app));
    type_text(&app, 1, "typed");
    script_window::cancel(&mut app).unwrap();
    assert_eq!(queued(&app), vec![Queued::Cancel], "the cancel waits for the typed text");
    run_to_end(&mut app);
    assert_eq!(log(&app), json!([[0, "typed"]]), "the disabled Cancel button is passed over for the close box");
}

#[test]
fn enter_with_the_focus_on_a_slider_clicks_the_default_button() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('slider', undefined, 2, 0, 5); w.add('button', undefined, 'OK'); vc.log(w.show());");
    assert!(until_window(&mut app));
    let mut on_slider = false;
    for _ in 0..8 {
        step(&mut app, vec![key(egui::Key::Tab)]);
        let out = access_frame(&mut app);
        on_slider = out
            .platform_output
            .accesskit_update
            .is_some_and(|u| u.nodes.iter().any(|(id, n)| *id == u.focus && n.role() == egui::accesskit::Role::Slider));
        if on_slider {
            break;
        }
    }
    assert!(on_slider, "Tab puts the focus on the slider");
    step(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!until_window(&mut app), "Enter clicks OK, which closes the dialog");
    assert_eq!(log(&app), json!([1]));
}

#[test]
fn the_dialog_closes_when_its_show_ends_and_the_script_runs_on() {
    let mut app = app();
    start(&mut app, "var w = new Window('dialog'); w.add('button', undefined, 'OK'); w.show(); while (true) {}");
    assert!(until_window(&mut app));
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    for _ in 0..3 {
        script_runs::poll(&mut app);
    }
    assert!(app.session.script_running(), "the script still runs");
    assert!(!is_open::<ScriptWindow>(&app), "the dialog its show() ended is closed");
    app.session.script_request_stop();
    assert!(!until_window(&mut app));
}

#[test]
fn stop_ends_the_run() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} {FORM} w.show();"));
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let nodes = access_nodes(&mut app);
    let stop = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some("Stop"));
    let b = stop.and_then(egui::accesskit::Node::bounds).expect("a Stop button");
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    assert!(!until_window(&mut app));
    assert_eq!(objects(&app), 0, "the run is put back");
    assert!(!is_open::<ScriptWindow>(&app));
}

#[test]
fn a_large_dialog_draws_in_a_small_window() {
    let mut app = app();
    let source = "var w = new Window('dialog', 'Big'); var p = w.add('panel', undefined, 'Lots'); \
        for (var i = 0; i < 200; i++) p.add('checkbox', undefined, 'Option ' + i); \
        var l = w.add('listbox', undefined, ['a', 'b']); var d = w.add('dropdownlist', undefined, ['x', 'y']); \
        w.add('slider', undefined, 2, 0, 5); w.add('progressbar', undefined, 1, 4); w.add('edittext', undefined, 'm', {multiline: true}); \
        w.add('button', undefined, 'OK'); vc.log(w.show());";
    start(&mut app, source);
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([1]));
}

#[test]
fn a_close_closes_the_dialog_after_a_click_on_a_control_it_lacks() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log(w.show());"));
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    assert!(give(&mut app, json!({"event": "click", "control": "missing"})).is_err());
    // Only `event` changes; `control` still names the missing control.
    let id = open_id(&app, KIND);
    with_host(&app, |host, ctx| host.set_json_field(ctx, id, "event", json!("close"))).unwrap().unwrap();
    script_window::confirm(&mut app).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([0]));
}

#[test]
fn a_cancel_while_a_handler_runs_reaches_the_dialog_s_next_wait() {
    let mut app = app();
    start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    give(&mut app, json!({"event": "click", "control": "Bold"})).unwrap();
    assert!(app.session.script_window().is_none(), "the click's handler has not run yet");
    script_window::cancel(&mut app).unwrap();
    assert_eq!(queued(&app), vec![Queued::Cancel]);
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    assert!(!until_window(&mut app), "the queued cancel clicks Cancel");
    assert_eq!(log(&app), json!([[2, "clicked"]]));
}

#[test]
fn a_queued_text_the_script_refuses_goes_back_in_its_field() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var name = w.add('edittext', undefined, 'first', {name: 'name'}); \
         var lock = w.add('checkbox', undefined, 'Lock'); lock.onClick = function () { name.enabled = false; }; \
         w.add('button', undefined, 'OK'); vc.log([w.show(), name.text]);",
    );
    assert!(until_window(&mut app));
    with_window(&app, |d| {
        d.queue(&UiEvent::Click(2));
        d.queue(&UiEvent::Change(1, UiValue::Text("Ann".into())));
    })
    .unwrap();
    step(&mut app, Vec::new());
    assert!(until_window(&mut app), "the click's handler disabled the field");
    step(&mut app, Vec::new());
    assert_eq!(typed(&app, 1).as_deref(), Some("Ann"), "the refused text stays in its field");
    give(&mut app, json!({"event": "click", "control": "OK"})).unwrap();
    assert!(!until_window(&mut app));
    assert_eq!(log(&app), json!([[1, "first"]]));
}

/// While a dialog over the ScriptUI dialog closes with the app's accepted answer at the next pass, a cancel, a confirm
/// and a set with an `action` are refused: the script gets no event, and the dialog over it keeps that answer. A set
/// without an `action` still sets the fields. Each request goes to a run of its own.
#[test]
fn an_accepted_dialog_over_it_holds_back_its_answers() {
    use craft::ui::dialog::HeldOk;
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};

    let click = json!([{"field": "event", "value": "click"}, {"field": "control", "value": "OK"}]);
    let mut wrong = Vec::new();
    for (method, params, answers) in [
        ("ui.dialog.cancel", json!({}), true),
        ("ui.dialog.set", json!({"fields": [], "action": "cancel"}), true),
        ("ui.dialog.confirm", json!({}), true),
        ("ui.dialog.set", json!({"fields": click, "action": "confirm"}), true),
        ("ui.dialog.set", json!({"fields": click}), false),
    ] {
        let mut app = app();
        start(&mut app, &format!("{FORM} vc.log([w.show(), name.text]);"));
        assert!(until_window(&mut app));
        let ctx = app.ui_ctx.clone().unwrap();
        let parent = open_id(&app, KIND);
        let over = HostedParamDialog::new(&ctx, "over", DialogFields::new(), |_| ParamDialog::new("over", "Over", vec![]));
        let options = crate::dialogs::host::HeldOptions { parent: Some(parent), cancel: None };
        let over = crate::dialogs::host::open_held_with(&mut app, over, |_, _| Ok(()), options).expect("the dialog over it opens");
        assert!(!with_host(&app, |h, c| h.confirm_by_id(c, over)).unwrap(), "OK waits for the app's answer");
        for _ in 0..2 {
            crate::dialogs::host::pump(&mut app, &ctx);
        }
        assert_eq!(with_host(&app, |h, _| h.held_state(over)).unwrap(), Some(HeldOk::Accepted), "the app accepted the OK");

        let (req, _) = ControlRequest::new(method, params.clone());
        let Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("{method}: not done") };
        let kept = with_host(&app, |h, _| h.held_state(over)).flatten() == Some(HeldOk::Accepted);
        let refused = r["error"].as_str().is_some_and(|e| e.contains("accepted answer"));
        let staged = with_window(&app, |d| {
            let fields = d.json_fields().unwrap();
            [fields["event"].clone(), fields["control"].clone()]
        });
        let as_expected = if answers { refused } else { r["ok"] == true && staged == Some([json!("click"), json!("OK")]) };
        if !as_expected || !kept || !queued(&app).is_empty() || app.session.script_window().is_none() {
            wrong.push(format!("{method} {params}: {r}, the dialog over it keeps its answer: {kept}"));
        }
    }
    assert!(wrong.is_empty(), "not as expected while a dialog over it closes: {wrong:#?}");
}

#[test]
fn a_button_its_on_draw_paints_without_its_own_look_is_still_read_and_clicked() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var b = w.add('button', undefined, 'Paint'); b.size = [80, 24]; \
         b.onDraw = function () { var g = this.graphics; g.rectPath(0, 0); g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [0, 0.5, 0])); \
           g.drawString('Paint', g.newPen(g.PenType.SOLID_COLOR, [1, 1, 1]), 4, 4); }; \
         b.onClick = function () { w.close(7); }; vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    access_nodes(&mut app);
    let nodes = access_nodes(&mut app);
    let found = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some("Paint"));
    let b = found.and_then(egui::accesskit::Node::bounds).expect("screen readers read the painted button as a button");
    let at = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    step(&mut app, vec![egui::Event::PointerMoved(at)]);
    step(&mut app, vec![button(true)]);
    step(&mut app, vec![button(false)]);
    assert!(!until_window(&mut app), "the click reached the button's handler, which closed the dialog");
    assert_eq!(log(&app), json!([7]));
}

#[test]
fn a_painted_button_without_text_is_read_by_its_name() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var b = w.add('button', undefined, '', {name: 'Swatch'}); b.size = [24, 24]; \
         b.onDraw = function () { var g = this.graphics; g.rectPath(0, 0); g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [1, 0, 0])); }; \
         vc.log(w.show());",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let nodes = access_nodes(&mut app);
    assert!(
        nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label() == Some("Swatch")),
        "screen readers read the painted button by the name the script gave it"
    );
}

#[test]
fn a_button_its_on_draw_paints_without_its_own_look_is_clicked_by_the_space_bar_and_enter() {
    for k in [egui::Key::Space, egui::Key::Enter] {
        let mut app = app();
        start(
            &mut app,
            "var w = new Window('dialog'); var b = w.add('button', undefined, 'Paint'); b.size = [80, 24]; w.add('button', undefined, 'OK'); \
             b.onDraw = function () { var g = this.graphics; g.rectPath(0, 0); g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [0, 0.5, 0])); }; \
             b.onClick = function () { w.close(7); }; vc.log(w.show());",
        );
        assert!(until_window(&mut app));
        step(&mut app, Vec::new());
        focus_painted(&mut app);
        step(&mut app, vec![key(k)]);
        assert!(!until_window(&mut app), "{k:?} clicked the button, whose handler closed the dialog");
        assert_eq!(log(&app), json!([7]), "{k:?} clicked the focused button, not the default one");
    }
}

/// Moves the keyboard focus with Tab to the button named "Paint".
fn focus_painted(app: &mut VectorcraftApp) {
    let focused = |app: &VectorcraftApp| {
        let ctx = app.ui_ctx.clone().unwrap();
        ctx.enable_accesskit();
        let dialogs = app.dialogs().unwrap();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| dialogs.with(|host| host.run(ui)));
        out.textures_delta.clear();
        out.platform_output
            .accesskit_update
            .is_some_and(|u| u.nodes.iter().any(|(id, n)| *id == u.focus && n.role() == egui::accesskit::Role::Button && n.label() == Some("Paint")))
    };
    for _ in 0..4 {
        if focused(app) {
            break;
        }
        step(app, vec![key(egui::Key::Tab)]);
    }
    assert!(focused(app), "Tab reaches the painted button");
}

/// The fill colors of the meshes and rectangles, and the texts, one pass of the dialog host paints.
fn painted(app: &VectorcraftApp) -> (Vec<egui::Color32>, Vec<String>) {
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect, ..Default::default() }, |ui| dialogs.with(|host| host.run(ui)));
    out.textures_delta.clear();
    let (mut fills, mut texts) = (Vec::new(), Vec::new());
    for (shape, _, _) in crate::testing::labels::painted_shapes(&out.shapes) {
        match shape {
            egui::Shape::Mesh(mesh) => fills.extend(mesh.vertices.iter().map(|v| v.color)),
            egui::Shape::Rect(rect) => fills.push(rect.fill),
            egui::Shape::Text(text) => texts.push(text.galley.text().to_string()),
            _ => {}
        }
    }
    (fills, texts)
}

fn painted_fills(app: &VectorcraftApp) -> Vec<egui::Color32> {
    painted(app).0
}

/// Static text in a font of its own and without a color of its own draws in the theme's text color, like the static text
/// beside it.
#[test]
fn static_text_without_a_color_of_its_own_takes_the_theme_s() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('statictext', undefined, 'Plain'); var t = w.add('statictext', undefined, 'Strong'); \
         t.graphics.font = ScriptUI.newFont(t.graphics.font.name, ScriptUI.FontStyle.BOLD, 20); w.show();",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let out = access_frame(&mut app);
    let ink = |text: &str| {
        let shapes = super::labels::text_shapes(&out);
        let (shape, _) = shapes.iter().find(|(shape, _)| shape.galley.text() == text).unwrap_or_else(|| panic!("{text} is painted"));
        shape.override_text_color.unwrap_or_else(|| match shape.galley.job.sections[0].format.color {
            egui::Color32::PLACEHOLDER => shape.fallback_color,
            color => color,
        })
    };
    assert_eq!(ink("Strong"), ink("Plain"));
}

#[test]
fn a_button_s_solid_background_fills_its_face() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var b = w.add('button', undefined, 'Tinted'); var g = b.graphics; \
         g.backgroundColor = g.newBrush(g.BrushType.SOLID_COLOR, [1, 0, 1]); w.show();",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let fills = painted_fills(&app);
    let magenta = egui::Color32::from_rgb(255, 0, 255);
    assert!(fills.contains(&magenta), "the face is painted in the brush's color: {fills:?}");
}

#[test]
fn a_static_text_its_on_draw_paints_without_its_own_look_shows_only_the_drawing_and_is_still_read() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); var t = w.add('statictext', undefined, 'Caption'); t.size = [80, 24]; \
         t.onDraw = function () { var g = this.graphics; g.drawString('Drawn', g.newPen(g.PenType.SOLID_COLOR, [0, 0, 0]), 0, 0); }; \
         w.add('edittext', undefined, 'x'); \
         var s = w.add('statictext', undefined, 'Unseen'); s.onDraw = function () { var g = this.graphics; g.rectPath(0, 0, 4, 4); \
         g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [0, 0, 0])); }; w.add('edittext', undefined, 'y'); w.show();",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let texts = painted(&app).1;
    assert!(texts.iter().any(|t| t.contains("Drawn")), "the drawing is painted: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("Caption")), "the static text's own look is not painted: {texts:?}");
    let nodes = access_nodes(&mut app);
    let read = |n: &egui::accesskit::Node| n.label() == Some("Drawn") || n.value() == Some("Drawn");
    let found: Vec<String> = nodes.iter().map(|(_, n)| format!("{:?} {:?} {:?}", n.role(), n.label(), n.value())).collect();
    assert!(nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::Label && read(n)), "screen readers read the text it shows: {found:?}");
    let w = app.session.script_window().unwrap();
    let prompt = script_window::prompt_of(&w, 2);
    assert_eq!(script_window::screen_reader_name(&w.nodes[2], &prompt), "Drawn", "the field after it is named by the text it shows");
    let prompt = script_window::prompt_of(&w, 4);
    assert_eq!(script_window::screen_reader_name(&w.nodes[4], &prompt), "Text", "a static text that draws no string names nothing");
}

#[test]
fn the_dialog_paints_its_own_background_and_on_draw_drawing() {
    let mut app = app();
    start(
        &mut app,
        "var w = new Window('dialog'); w.add('statictext', undefined, 'Hi'); var g = w.graphics; \
         g.backgroundColor = g.newBrush(g.BrushType.SOLID_COLOR, [0, 1, 0]); \
         w.onDraw = function () { var d = this.graphics; d.rectPath(0, 0, 20, 20); d.fillPath(d.newBrush(d.BrushType.SOLID_COLOR, [1, 0, 1])); }; \
         w.show();",
    );
    assert!(until_window(&mut app));
    step(&mut app, Vec::new());
    let fills = painted_fills(&app);
    assert!(fills.contains(&egui::Color32::from_rgb(0, 255, 0)), "the dialog's background brush is painted");
    assert!(fills.contains(&egui::Color32::from_rgb(255, 0, 255)), "the dialog's onDraw drawing is painted");
}
