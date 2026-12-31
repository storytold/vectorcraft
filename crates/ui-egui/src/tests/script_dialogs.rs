//! A script's `alert`, `confirm` and `prompt` in the app: the dialog the run waits at, its buttons,
//! Enter and Escape, Stop, another dialog in the way, quitting while it waits, and the same answers
//! given by a run with nobody to ask; and the Color Picker of `app.showColorPicker`. The helpers
//! over the dialog host are shared with the other script tests.

use craft::color_ui::ui::{ColorPickerDialog, PickedColor, PickedSwatch};
use craft::ui::dialog::{DialogId, StackDialog, StandardPrompt};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::dialogs::color_picker;
use crate::dialogs::script_run::{self, CLOSE_KIND, CloseQuestion, NOTICE_KIND, ScriptNotice};
use crate::{VectorcraftApp, menus, script_runs};

include!("../tests/support/tests/script_dialogs.rs");

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

const DRAW: &str = "vc.run('shape.rectangle', {x:0,y:0,width:10,height:10});";

fn start(app: &mut VectorcraftApp, source: &str) {
    menus::run_ui_command(app, "ui.runScript", &json!({"source": source, "name": "d.js"})).unwrap().unwrap();
}

/// Takes the answers the dialogs gave, as the frame's pump does.
pub(super) fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    script_run::pump(app, &ctx);
}

pub(super) fn is_open<D: StackDialog>(app: &VectorcraftApp) -> bool {
    script_run::with_host(app, |host, _| host.is_open::<D>()).unwrap()
}

/// The id of the open dialog with `key`.
pub(super) fn open_id(app: &VectorcraftApp, key: &str) -> DialogId {
    let open = script_run::with_host(app, |host, _| host.open_dialogs()).unwrap();
    open.into_iter().find(|d| d.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no open dialog {key}")).id
}

/// The fields of the open dialog with `key`.
pub(super) fn fields(app: &VectorcraftApp, key: &str) -> Value {
    let open = script_run::with_host(app, |host, _| host.open_dialogs()).unwrap();
    open.into_iter().find(|d| d.key.as_deref() == Some(key)).and_then(|d| d.fields).unwrap()
}

/// `ui.dialog.set` of one field.
pub(super) fn set(app: &VectorcraftApp, key: &str, field: &str, value: Value) -> Result<(), String> {
    let id = open_id(app, key);
    script_run::with_host(app, |host, ctx| host.set_json_field(ctx, id, field, value)).unwrap()
}

/// `ui.dialog.confirm`, then the frame's pump.
pub(super) fn confirm(app: &mut VectorcraftApp, key: &str) -> bool {
    let id = open_id(app, key);
    let done = script_run::with_host(app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap();
    pump(app);
    done
}

/// `ui.dialog.cancel`, then the frame's pump.
pub(super) fn cancel(app: &mut VectorcraftApp, key: &str) {
    let id = open_id(app, key);
    script_run::with_host(app, |host, ctx| host.cancel_by_id(ctx, id)).unwrap();
    pump(app);
}

/// Opens a question the run knows nothing about, over whatever is open.
pub(super) fn open_blocker(app: &VectorcraftApp) {
    let blocker = StandardPrompt::custom("Blocked").button(craft::ui::dialog::PromptChoice::Proceed, "OK");
    script_run::with_host(app, |host, _| host.open(CloseQuestion(blocker))).unwrap();
}

/// One pass of the dialog host with `events`; a key pressed in it is let go in a second pass, as a
/// person lets go of it. Returns the last pass's output.
pub(super) fn frame(app: &VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let released: Vec<egui::Event> = events
        .iter()
        .filter_map(|e| match e {
            egui::Event::Key { key, physical_key, modifiers, pressed: true, .. } => {
                Some(egui::Event::Key { key: *key, physical_key: *physical_key, pressed: false, repeat: false, modifiers: *modifiers })
            }
            _ => None,
        })
        .collect();
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0)));
    let pressed = !released.is_empty();
    let mut last = egui::FullOutput::default();
    for events in std::iter::once(events).chain(pressed.then_some(released)) {
        last = ctx.run_ui(egui::RawInput { events, screen_rect, ..Default::default() }, |ui| dialogs.with(|host| host.run(ui)));
        last.textures_delta.clear();
    }
    last
}

pub(super) fn key(k: egui::Key) -> egui::Event {
    egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }
}

/// Polls the run until it ends, or until its dialog is open (true).
fn until_dialog(app: &mut VectorcraftApp) -> bool {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return false;
        }
        script_runs::poll(app);
        if is_open::<ScriptNotice>(app) {
            return true;
        }
    }
    panic!("the script neither ended nor opened a dialog");
}

fn log(app: &VectorcraftApp) -> Value {
    app.session.script_report().unwrap()["log"].clone()
}

#[test]
fn alert_waits_and_stop_rolls_back_first_dialog() {
    for stop_with_cancel in [false, true] {
        let mut app = app();
        start(&mut app, &format!("{DRAW} while (1) {{ alert('x'); }}"));
        assert!(until_dialog(&mut app));
        let f = fields(&app, NOTICE_KIND);
        assert_eq!((f["kind"].as_str(), f["message"].as_str(), f["title"].clone()), (Some("alert"), Some("x"), Value::Null));
        for _ in 0..5 {
            script_runs::poll(&mut app);
        }
        assert!(app.session.script_running(), "the run waits at the dialog");
        assert_eq!(objects(&app), 0);
        if stop_with_cancel {
            cancel(&mut app, NOTICE_KIND);
        } else {
            set(&app, NOTICE_KIND, "answer", json!("stop")).unwrap();
            assert!(confirm(&mut app, NOTICE_KIND));
        }
        assert!(!is_open::<ScriptNotice>(&app));
        assert!(!until_dialog(&mut app));
        assert_eq!(objects(&app), 0);
        assert_eq!(app.ui.status, "The script was stopped and its changes were undone");
        assert_eq!(app.session.script_report().unwrap()["dialogs"][0]["answer"], "stop");
    }
}

#[test]
fn confirm_enter_uses_no_as_default() {
    for (no_as_default, want) in [(true, false), (false, true)] {
        let mut app = app();
        start(&mut app, &format!("vc.log(confirm('Go?', {no_as_default}));"));
        assert!(until_dialog(&mut app));
        frame(&app, vec![]);
        frame(&app, vec![]);
        frame(&app, vec![key(egui::Key::Enter)]);
        pump(&mut app);
        assert!(!is_open::<ScriptNotice>(&app), "Enter answers the dialog: noAsDefault {no_as_default}");
        assert!(!until_dialog(&mut app));
        assert_eq!(log(&app), json!([want]), "noAsDefault {no_as_default}");
    }
    for no_as_default in [false, true] {
        let mut app = app();
        start(&mut app, &format!("vc.log(confirm('Go?', {no_as_default}));"));
        assert!(until_dialog(&mut app));
        frame(&app, vec![]);
        frame(&app, vec![]);
        frame(&app, vec![key(egui::Key::Escape)]);
        pump(&mut app);
        assert!(!until_dialog(&mut app));
        assert_eq!(log(&app), json!([false]), "Escape is No: noAsDefault {no_as_default}");
    }
}

#[test]
fn prompt_ok_and_cancel_return_values() {
    let mut app = app();
    start(&mut app, "vc.log(prompt('Name', 'pre', 'Ask')); vc.log(prompt('Again', 'x'));");
    assert!(until_dialog(&mut app));
    let heading = script_run::with_host(&app, |host, _| host.get::<ScriptNotice>().map(ScriptNotice::heading)).unwrap();
    assert_eq!(heading.as_deref(), Some("Ask"));
    assert_eq!(fields(&app, NOTICE_KIND)["value"], "pre");
    set(&app, NOTICE_KIND, "value", json!("typed")).unwrap();
    assert!(confirm(&mut app, NOTICE_KIND));
    assert!(until_dialog(&mut app));
    cancel(&mut app, NOTICE_KIND);
    assert!(!until_dialog(&mut app));
    assert_eq!(log(&app), json!(["typed", null]));
    let mut app = self::app();
    start(&mut app, "vc.log(prompt('Name', ''));");
    assert!(until_dialog(&mut app));
    let e = set(&app, NOTICE_KIND, "answer", json!("yes")).unwrap_err();
    assert!(e.contains("ok, cancel, stop"), "{e}");
    assert!(is_open::<ScriptNotice>(&app), "a wrong answer leaves the dialog open");
    assert!(confirm(&mut app, NOTICE_KIND));
    assert!(!until_dialog(&mut app));
    assert_eq!(log(&app), json!([""]), "OK with an empty field gives an empty string");
}

#[test]
fn the_dialog_opens_in_the_frame_the_run_waits() {
    let mut app = app();
    start(&mut app, "alert('x');");
    script_runs::poll(&mut app);
    assert!(is_open::<ScriptNotice>(&app), "no later frame is drawn while the run waits");
}

#[test]
fn a_prompt_text_past_the_limit_keeps_the_dialog_open() {
    let mut app = app();
    start(&mut app, "vc.log(prompt('Name', ''));");
    assert!(until_dialog(&mut app));
    let long = "x".repeat(vectorcraft_engine::script::dialogs::MAX_PROMPT_BYTES + 1);
    let e = set(&app, NOTICE_KIND, "value", json!(long)).unwrap_err();
    assert!(e.contains("bytes"), "{e}");
    assert!(is_open::<ScriptNotice>(&app), "the refused value leaves the dialog open");
    assert!(app.session.script_dialog().is_some(), "the run still waits");
    set(&app, NOTICE_KIND, "value", json!("ok")).unwrap();
    assert!(confirm(&mut app, NOTICE_KIND));
    assert!(!until_dialog(&mut app));
    assert_eq!(log(&app), json!(["ok"]));
}

#[test]
fn dialog_wait_survives_another_modal() {
    let mut app = app();
    start(&mut app, "alert('x');");
    open_blocker(&app);
    for _ in 0..3 {
        script_runs::poll(&mut app);
    }
    assert!(is_open::<CloseQuestion>(&app), "the open dialog stays");
    assert!(!is_open::<ScriptNotice>(&app), "nothing opens over it");
    assert!(app.session.script_running());
    cancel(&mut app, CLOSE_KIND);
    assert!(until_dialog(&mut app), "the script's dialog opens once the other one closes");
}

/// While a panel shows in its icon column's flyout, a script's dialogs open at once: its `alert`, its Color Picker, its
/// folder dialog and its ScriptUI dialog. The flyout is not a dialog, and the run does not wait for it to close.
#[test]
fn a_scripts_dialogs_open_while_a_panel_shows_in_its_flyout() {
    use crate::dialogs::script_run::{PICKER_KIND, ScriptFiles};
    use crate::dialogs::script_window::ScriptWindow;
    let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app());
    let flyout = |app: &VectorcraftApp| app.ui.open_panel.as_deref() == Some("imageTrace");
    start(
        &mut app,
        "alert('x'); app.showColorPicker(new RGBColor()); vc.log(Folder.selectDialog('Folder') === null); \
         var w = new Window('dialog'); w.add('statictext', undefined, 'Hi'); vc.log(w.show());",
    );
    script_runs::poll(&mut app);
    assert!(is_open::<ScriptNotice>(&app) && flyout(&app), "the alert opens over the flyout");
    assert!(confirm(&mut app, NOTICE_KIND));
    assert!(until_picker(&mut app) && flyout(&app), "the Color Picker opens over the flyout");
    answer_picker(&mut app, false);
    let until = |app: &mut VectorcraftApp, open: fn(&VectorcraftApp) -> bool| {
        (0..10_000).any(|_| {
            script_runs::poll(app);
            open(app)
        })
    };
    assert!(until(&mut app, is_open::<ScriptFiles>) && flyout(&app), "the folder dialog opens over the flyout");
    cancel(&mut app, PICKER_KIND);
    assert!(until(&mut app, is_open::<ScriptWindow>) && flyout(&app), "the ScriptUI dialog opens over the flyout");
    crate::dialogs::script_window::cancel(&mut app).unwrap();
    assert!(!until_dialog(&mut app), "the run ends");
    assert_eq!(log(&app), json!([true, 0]));
}

#[test]
fn close_while_notification_waits_abandons_or_resumes() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} vc.log(prompt('Name', ''));"));
    assert!(until_dialog(&mut app));
    set(&app, NOTICE_KIND, "value", json!("half")).unwrap();
    script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    script_runs::poll(&mut app);
    assert!(is_open::<CloseQuestion>(&app), "the run goes on waiting");
    cancel(&mut app, CLOSE_KIND);
    assert_eq!(fields(&app, NOTICE_KIND)["value"], "half", "Cancel shows the dialog again as it was");
    script_run::ask_to_close(&mut app);
    assert!(confirm(&mut app, CLOSE_KIND));
    assert!(!app.session.script_running());
    assert!(!is_open::<ScriptNotice>(&app), "no dialog is left for the abandoned run");
    assert_eq!(objects(&app), 0);
    assert_eq!(app.ui.status, "The script was stopped and its changes were undone");
}

#[test]
fn close_question_ends_with_a_run_stopped_another_way() {
    let mut app = app();
    start(&mut app, &format!("{DRAW} vc.log(prompt('Name', ''));"));
    assert!(until_dialog(&mut app));
    script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app));
    assert_eq!(app.run("script.stop", json!({})).unwrap()["stopped"], true);
    script_runs::poll(&mut app);
    assert!(!app.session.script_running());
    assert!(!is_open::<CloseQuestion>(&app), "the question about a run that has ended closes");
    assert!(!is_open::<ScriptNotice>(&app), "the dialog the run no longer waits at is not shown again");
    assert_eq!(objects(&app), 0);
    // A run asked to stop no longer waits at its dialog: the question stays, over nothing.
    let mut app = self::app();
    start(&mut app, &format!("{DRAW} vc.log(prompt('Name', ''));"));
    assert!(until_dialog(&mut app));
    script_run::ask_to_close(&mut app);
    app.run("script.stop", json!({})).unwrap();
    script_run::forget::<ScriptNotice>(&app);
    assert!(is_open::<CloseQuestion>(&app), "the run has not ended yet");
    cancel(&mut app, CLOSE_KIND);
    assert!(!is_open::<ScriptNotice>(&app), "Cancel does not show a dialog the run no longer waits at");
}

#[test]
fn notification_message_with_control_characters_and_a_multiline_title() {
    let mut app = app();
    let long = "word ".repeat(3_000);
    start(&mut app, &format!("alert({long:?} + '\\u0007\\r\\n', 'T\\nitle', true);"));
    assert!(until_dialog(&mut app));
    let heading = script_run::with_host(&app, |host, _| host.get::<ScriptNotice>().map(ScriptNotice::heading)).unwrap();
    assert_eq!(heading.as_deref(), Some("T\u{240a}itle"));
    assert!(confirm(&mut app, NOTICE_KIND));
    assert!(!until_dialog(&mut app));
    assert_eq!(app.session.script_report().unwrap()["dialogs"][0]["errorIcon"], true);
}

#[test]
fn the_app_and_a_run_with_nobody_to_ask_give_the_same_results() {
    let source = "vc.log(confirm('a', true, 'T')); vc.log(prompt('b', 'p')); alert('c', undefined, false); vc.log('done');";
    let mut app = app();
    start(&mut app, source);
    for a in ["yes", "ok", "ok"] {
        assert!(until_dialog(&mut app));
        set(&app, NOTICE_KIND, "answer", json!(a)).unwrap();
        assert!(confirm(&mut app, NOTICE_KIND));
    }
    assert!(!until_dialog(&mut app));
    let framed = app.session.script_report().unwrap().clone();
    let mut s = Session::new();
    let given = json!([{"kind": "confirm", "value": true}, {"kind": "prompt", "value": "p"}, {"kind": "alert", "value": "ok"}]);
    let headless = s.execute("script.run", &json!({"source": source, "name": "d.js", "answers": given})).unwrap();
    assert_eq!(framed["log"], headless["log"]);
    assert_eq!(framed["dialogs"], headless["dialogs"]);
    assert_eq!(framed["log"], json!([true, "p", "done"]));
}

/// Is the Color Picker of the script's `app.showColorPicker` open?
fn picker_open(app: &VectorcraftApp) -> bool {
    let id = color_picker::script_picker(app);
    id.is_some_and(|id| script_run::with_host(app, |host, _| host.get_by_id::<ColorPickerDialog>(id).is_some()).unwrap())
}

/// Polls the run until it ends, or until its Color Picker is open (true).
fn until_picker(app: &mut VectorcraftApp) -> bool {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return false;
        }
        script_runs::poll(app);
        if picker_open(app) {
            return true;
        }
    }
    panic!("the script neither ended nor opened the Color Picker");
}

/// Answers the script's Color Picker with OK (or Cancel), then runs the frame's picker pump.
fn answer_picker(app: &mut VectorcraftApp, ok: bool) {
    let id = color_picker::script_picker(app).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let done = script_run::with_host(app, |host, ctx| if ok { host.confirm_by_id(ctx, id) } else { host.cancel_by_id(ctx, id) }).unwrap();
    assert!(done);
    color_picker::pump(app, &ctx);
}

#[test]
fn the_color_picker_waits_and_answers_the_run() {
    let mut app = app();
    // A selected object, which a picker that previews would paint.
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
    let gray = "var g = new GrayColor(); g.gray = 40;";
    start(
        &mut app,
        &format!(
            "{DRAW} var c = new RGBColor(); c.red = 255; var p = app.showColorPicker(c); vc.log([p.typename, p.red, p.green, p.blue].join()); \
             {gray} var q = app.showColorPicker(g); vc.log([q.typename, q.gray].join()); var r = app.showColorPicker(g); vc.log([r.typename, r.gray].join());"
        ),
    );
    assert!(until_picker(&mut app));
    assert!(!is_open::<ScriptNotice>(&app), "the picker opens in place of a notice");
    set(&app, color_picker::SCRIPT_KEY, "color", json!("#00ff00")).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    app.ui.status.clear();
    color_picker::pump(&mut app, &ctx);
    // A preview would begin an edit, which the running script refuses with a status message.
    assert_eq!(app.ui.status, "", "the picker starts no preview");
    assert_ne!(crate::panels::current_paints(&app).0.color().map(|c| c.to_hex()).as_deref(), Some("#00ff00"), "the selection shows no preview");
    answer_picker(&mut app, true);
    assert!(until_picker(&mut app), "the next call opens the picker again");
    answer_picker(&mut app, true);
    assert!(until_picker(&mut app));
    answer_picker(&mut app, false);
    assert!(!until_picker(&mut app));
    assert_eq!(
        log(&app),
        json!(["RGBColor,0,255,0", "GrayColor,40", "GrayColor,40"]),
        "OK gives the color picked, untouched its own color, Cancel the color given"
    );
    assert_ne!(crate::panels::current_paints(&app).0.color().map(|c| c.to_hex()).as_deref(), Some("#00ff00"), "OK paints nothing");
    let dialogs = app.session.script_report().unwrap()["dialogs"].clone();
    assert_eq!(dialogs[2]["answer"], Value::Null, "Cancel is listed as null");
}

#[test]
fn the_same_color_set_in_another_model_is_a_new_pick() {
    let mut app = app();
    start(&mut app, "var g = new GrayColor(); g.gray = 40; var p = app.showColorPicker(g); vc.log(p.typename);");
    assert!(until_picker(&mut app));
    // The gray's own sRGB, set as a plain color, as a screen sample sets one.
    let open = app.color_dialogs.pickers.iter().find(|o| Some(o.id) == color_picker::script_picker(&app)).map(|o| (o.id, o.start)).unwrap();
    script_run::with_host(&app, |host, _| host.get_mut_by_id::<ColorPickerDialog>(open.0).map(|d| d.set_color(PickedColor::rgb(open.1)))).unwrap();
    answer_picker(&mut app, true);
    assert!(!until_picker(&mut app));
    assert_eq!(log(&app), json!(["RGBColor"]), "the same sRGB as a plain color is an RGB pick, not the gray the script gave");
}

#[test]
fn stopping_or_quitting_the_run_closes_its_color_picker() {
    let source = format!("{DRAW} var c = new RGBColor(); app.showColorPicker(c); vc.log('after');");
    let mut app = app();
    start(&mut app, &source);
    assert!(until_picker(&mut app));
    assert_eq!(app.run("script.stop", json!({})).unwrap()["stopped"], true);
    assert!(!until_picker(&mut app));
    assert!(!picker_open(&app), "no picker is left for the stopped run");
    assert!(color_picker::script_picker(&app).is_none());
    assert_eq!(objects(&app), 0, "the run's edit goes back");
    assert_eq!(log(&app), json!([]));
    let mut app = self::app();
    start(&mut app, &source);
    assert!(until_picker(&mut app));
    script_run::ask_to_close(&mut app);
    assert!(is_open::<CloseQuestion>(&app), "quitting asks over the picker");
    cancel(&mut app, CLOSE_KIND);
    assert!(picker_open(&app), "Cancel shows the picker again");
    script_run::ask_to_close(&mut app);
    assert!(confirm(&mut app, CLOSE_KIND));
    assert!(!app.session.script_running());
    assert!(!picker_open(&app), "no picker is left for the abandoned run");
    assert_eq!(objects(&app), 0);
}

#[test]
fn stopping_the_run_ends_only_the_screen_pick_its_color_picker_started() {
    use craft::color_ui::ui::ScreenPickGesture;
    let source = "var c = new RGBColor(); app.showColorPicker(c);";
    for own in [true, false] {
        let mut app = app();
        start(&mut app, source);
        assert!(until_picker(&mut app));
        let ctx = app.ui_ctx.clone().unwrap();
        let id = color_picker::script_picker(&app).unwrap();
        let started = if own {
            crate::screen_color::hold(&mut app, &ctx, color_picker::owner(id), ScreenPickGesture::Clicked)
        } else {
            crate::screen_color::hold(&mut app, &ctx, "fill", ScreenPickGesture::Clicked)
        };
        assert_eq!(started, None);
        assert!(app.screen_pick.busy());
        assert_eq!(app.run("script.stop", json!({})).unwrap()["stopped"], true);
        assert!(!until_picker(&mut app));
        assert_eq!(app.screen_pick.busy(), !own, "own pick {own}: only the picker's own pick ends with it");
    }
}

#[test]
fn the_color_picker_opens_on_the_scripts_color_with_only_web_colors_left_on() {
    let mut app = app();
    let ctx = app.ui_ctx.clone().unwrap();
    // A frame of the window's dialogs starts the open pickers with the app's host, whose settings
    // keep what a picker remembers.
    let frame = |app: &mut VectorcraftApp| {
        let _ = crate::testing::part_frame(app, &ctx, egui::RawInput::default(), |app, ui| {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
        });
    };
    // A fill picker closed with Only Web Colors on, which later fill pickers recall.
    color_picker::open(&mut app, &json!({})).unwrap();
    frame(&mut app);
    set(&app, "fill", "webColors", json!(true)).unwrap();
    let id = open_id(&app, "fill");
    assert!(script_run::with_host(&app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap());
    color_picker::pump(&mut app, &ctx);
    color_picker::open(&mut app, &json!({})).unwrap();
    frame(&mut app);
    assert_eq!(fields(&app, "fill")["webColors"], json!(true), "the next fill picker recalls Only Web Colors");
    let id = open_id(&app, "fill");
    assert!(script_run::with_host(&app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap());
    color_picker::pump(&mut app, &ctx);
    // A frame without the picker drops its overlay.
    frame(&mut app);
    assert!(!script_run::busy(&app), "no picker is left open");
    start(
        &mut app,
        "var c = new RGBColor(); c.red = 18; c.green = 52; c.blue = 86; var p = app.showColorPicker(c); vc.log([p.typename, p.red, p.green, p.blue].join());",
    );
    assert!(until_picker(&mut app));
    frame(&mut app);
    answer_picker(&mut app, true);
    assert!(!until_picker(&mut app));
    assert_eq!(log(&app), json!(["RGBColor,18,52,86"]), "untouched OK gives the script's color, not its nearest web color");
}

#[test]
fn a_pick_takes_the_model_of_the_document_the_script_made() {
    for (doc, made, want) in [("{}", "CMYK", "CMYKColor"), ("{\"colorMode\": \"cmyk\"}", "RGB", "RGBColor")] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), crate::Services::default()));
        app.run("file.new", serde_json::from_str(doc).unwrap()).unwrap();
        app.session.prefs.show_external_script_warning = false;
        start(
            &mut app,
            &format!(
                "app.documents.add(DocumentColorSpace.{made}, 50, 60, 1); var c = new RGBColor(); c.red = 255; \
                 var p = app.showColorPicker(c); vc.log(p.typename);"
            ),
        );
        assert!(until_picker(&mut app));
        set(&app, color_picker::SCRIPT_KEY, "color", json!("#00ff00")).unwrap();
        answer_picker(&mut app, true);
        assert!(!until_picker(&mut app));
        assert_eq!(log(&app), json!([want]), "an RGB pick in the {made} document the script made");
    }
}

/// An RGB pick in the CMYK document a script made and assigned its own profiles separates through
/// those profiles, not through the profiles of the document the window shows: a hex pick, and RGB
/// values typed into the picker, which show the green they show in the window's RGB space. A swatch
/// of that document gives its own color.
#[test]
fn a_pick_separates_through_the_profiles_of_the_scripts_document() {
    const CHILD: &str = "VECTORCRAFT_TEST_SCRIPT_PICK_DOC_PROFILE";
    if std::env::var_os(CHILD).is_none() {
        // Color settings are process-wide: assign the profiles in a separate test process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::script_dialogs::a_pick_separates_through_the_profiles_of_the_scripts_document", "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "isolated document profile test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
        return;
    }
    use craft::theme::{ModelValues, Srgba};
    use vectorcraft_color::Color;
    use vectorcraft_color::cms;
    let srgb = [128.0 / 255.0, 160.0 / 255.0, 96.0 / 255.0];
    // The green in a context's RGB space: the display color (a hex pick), or the window's RGB values
    // converted from the window's RGB profile (typed values).
    let inks = |ctx: std::sync::Arc<cms::Cms>, native: bool| {
        let c = if native {
            let window = cms::for_document(None, None);
            let [r, g, b] = window.srgb_to_rgb(srgb);
            window.convert_into(&ctx, &Color::rgb(r, g, b), ctx.settings().intent)
        } else {
            crate::screen_color::sampled(&ctx, srgb)
        };
        cms::with_active(ctx, || c.to_cmyk_managed(cms::active().settings().intent))
    };
    let nums = |s: &str| s.split(',').skip(1).map(|v| v.parse::<f64>().unwrap()).collect::<Vec<_>>();
    for native in [false, true] {
        let own = inks(cms::for_document(Some(cms::WIDE_GAMUT_RGB), Some(cms::FOGRA51_CMYK)), native);
        let shown = inks(cms::for_document(None, None), native);
        assert_ne!(own, shown, "the two profiles separate green differently");
        let [c, m, y, k] = own;
        let want = format!("CMYKColor,{},{},{},{}", c * 100.0, m * 100.0, y * 100.0, k * 100.0);
        let mut app = app();
        start(
            &mut app,
            &format!(
                "app.documents.add(DocumentColorSpace.CMYK, 50, 60, 1); vc.run('edit.assignProfile', {{rgb: '{}', cmyk: '{}'}}); \
                 var c = new RGBColor(); c.red = 255; var p = app.showColorPicker(c); \
                 vc.log([p.typename, p.cyan, p.magenta, p.yellow, p.black].join());",
                cms::WIDE_GAMUT_RGB,
                cms::FOGRA51_CMYK
            ),
        );
        assert!(until_picker(&mut app));
        if native {
            let id = color_picker::script_picker(&app).unwrap();
            let green = PickedColor::in_model(Srgba::rgb(srgb[0], srgb[1], srgb[2]), ModelValues::new("rgb", &[128.0, 160.0, 96.0]));
            script_run::with_host(&app, |host, _| host.get_mut_by_id::<ColorPickerDialog>(id).map(|d| d.set_color(green))).unwrap();
        } else {
            set(&app, color_picker::SCRIPT_KEY, "color", json!("#80a060")).unwrap();
        }
        answer_picker(&mut app, true);
        assert!(!until_picker(&mut app));
        let got = log(&app)[0].as_str().unwrap().to_string();
        assert_eq!(got.split(',').next(), Some("CMYKColor"));
        for (g, w) in nums(&got).iter().zip(nums(&want)) {
            assert!((g - w).abs() < 0.01, "typed RGB {native}: picked {got}, the script's document separates green as {want}");
        }
    }

    // A swatch gives its own color: stored inks as they are, and RGB values in the document's RGB space.
    let green = |ctx: std::sync::Arc<cms::Cms>| {
        let [r, g, b] = srgb;
        cms::with_active(ctx, || Color::rgb(r, g, b).to_cmyk_managed(cms::active().settings().intent))
    };
    let own = green(cms::for_document(Some(cms::WIDE_GAMUT_RGB), Some(cms::FOGRA51_CMYK)));
    assert_ne!(own, green(cms::for_document(None, None)), "the two documents separate the RGB swatch differently");
    for (name, want) in [("Script ink", [0.2, 0.4, 0.6, 0.3]), ("Script green", own)] {
        let mut app = app();
        start(
            &mut app,
            &format!(
                "app.documents.add(DocumentColorSpace.CMYK, 50, 60, 1); vc.run('edit.assignProfile', {{rgb: '{}', cmyk: '{}'}}); \
                 vc.run('swatch.new', {{name: 'Script ink', color: 'cmyk 20 40 60 30', keepModel: true}}); \
                 vc.run('swatch.new', {{name: 'Script green', color: '#80a060', keepModel: true}}); \
                 var c = new RGBColor(); c.red = 255; var p = app.showColorPicker(c); \
                 vc.log([p.typename, p.cyan, p.magenta, p.yellow, p.black].join());",
                cms::WIDE_GAMUT_RGB,
                cms::FOGRA51_CMYK
            ),
        );
        assert!(until_picker(&mut app));
        let id = color_picker::script_picker(&app).unwrap();
        let view = &app.color_dialogs.pickers.iter().find(|open| open.id == id).unwrap().view;
        let index = view[0].2.iter().position(|swatch| swatch.name == name).expect("the script's swatch is listed");
        let picked = script_run::with_host(&app, |host, _| {
            host.get_mut_by_id::<ColorPickerDialog>(id).and_then(|dialog| dialog.pick_swatch(PickedSwatch::new(0, index)))
        });
        assert_eq!(picked, Some(Some(())), "the picker takes {name}");
        answer_picker(&mut app, true);
        assert!(!until_picker(&mut app));
        let got = log(&app)[0].as_str().unwrap().to_string();
        assert_eq!(got.split(',').next(), Some("CMYKColor"));
        for (g, w) in nums(&got).iter().zip(want) {
            assert!((g - f64::from(w) * 100.0).abs() < 0.01, "{name}: picked {got}, want {want:?}");
        }
    }
}

/// An answer that `ui.dialog.confirm` gives a script's dialog is marked as automation's own, so the
/// frame that takes it later, which automation does not drive, still knows who gave it.
#[test]
fn an_answer_confirmed_by_automation_says_so_when_it_is_taken() {
    let mut app = app();
    start(&mut app, "confirm('Go?');");
    assert!(until_dialog(&mut app));
    let id = open_id(&app, NOTICE_KIND);
    assert!(script_run::with_host(&app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap());
    let taken = script_run::with_host(&app, |host, _| host.take::<ScriptNotice>()).unwrap();
    let Some(craft::ui::dialog::DialogResult::Ok(answer)) = taken else { panic!("the dialog has an answer") };
    assert_eq!((answer.answer, answer.automated), ("yes", true));
}

/// Only the person at the keyboard turns off the external script warning: Yes from automation, set
/// as the answer or given in a pass automation drives, is refused, the warning stays on and the
/// question opens again; No is taken from automation.
#[test]
fn only_the_person_turns_off_the_external_script_warning() {
    let mut app = app();
    app.session.prefs.show_external_script_warning = true;
    // The warning before the run itself is answered by the person.
    start(&mut app, "app.preferences.setBooleanPreference('ShowExternalJSXWarning', false); vc.log('done');");
    if is_open::<script_run::RunQuestion>(&app) {
        let id = open_id(&app, script_run::KIND);
        script_run::with_host(&app, |host, ctx| host.confirm_by_id(ctx, id)).unwrap();
        pump(&mut app);
    }
    assert!(until_dialog(&mut app));
    assert_eq!(set(&app, NOTICE_KIND, "answer", json!("yes")).unwrap_err(), script_run::WARNING_BY_PERSON);
    assert!(is_open::<ScriptNotice>(&app), "the question stays open");
    assert!(app.session.script_dialog().is_some(), "the run still waits");

    script_run::forget::<ScriptNotice>(&app);
    app.ui.answering_control = true;
    let yes = script_run::ScriptAnswer { kind: "confirm".into(), answer: "yes", value: String::new(), automated: false };
    script_run::settle_notice(&mut app, craft::ui::dialog::DialogResult::Ok(yes));
    app.ui.answering_control = false;
    assert_eq!(app.ui.status, script_run::WARNING_BY_PERSON);
    assert!(is_open::<ScriptNotice>(&app), "the question opens again");
    assert!(app.session.script_dialog().is_some(), "the run still waits");

    // Yes that automation gave is refused in a later frame that automation does not drive.
    script_run::forget::<ScriptNotice>(&app);
    app.ui.status = String::new();
    let yes = script_run::ScriptAnswer { kind: "confirm".into(), answer: "yes", value: String::new(), automated: true };
    script_run::settle_notice(&mut app, craft::ui::dialog::DialogResult::Ok(yes));
    assert_eq!(app.ui.status, script_run::WARNING_BY_PERSON);
    assert!(is_open::<ScriptNotice>(&app), "the question opens again");
    assert!(app.session.script_dialog().is_some(), "the run still waits");
    assert!(app.session.prefs.show_external_script_warning, "the warning stays on");

    set(&app, NOTICE_KIND, "answer", json!("no")).unwrap();
    assert!(confirm(&mut app, NOTICE_KIND), "No is taken from automation");
    assert!(!until_dialog(&mut app));
    assert!(app.session.prefs.show_external_script_warning, "the warning stays on");
}
