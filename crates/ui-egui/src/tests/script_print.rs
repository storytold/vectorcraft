//! A script's jobs for a printer (`Document.print` without a file): the run lists the print
//! service's printers, and its jobs are sent after it ends, only when the person at the keyboard
//! approves them with a click on Print.

use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::DialogResult;
use egui::{Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use super::script_dialogs::{cancel, confirm, fields, is_open, pump, set};
use crate::dialogs::script_run::{self, PRINT_BY_PERSON, PRINT_ENABLE_DELAY_SECS, PRINT_KIND, PRINTS_DROPPED, PrintAnswer, ScriptPrint};
use crate::print::{PrintJob, PrintService, Printer};
use crate::script_palettes::PaletteWindow;
use crate::{Services, VectorcraftApp, menus, script_runs};

/// What the service was sent: (printer, title, bytes).
type Sent = Rc<RefCell<Vec<(Option<String>, String, Vec<u8>)>>>;

/// A print service that records the jobs it is sent, with the printers `names` (the first one the
/// default), which lets scripts print when `scripts` is true.
struct Spool {
    sent: Sent,
    names: Rc<RefCell<Vec<String>>>,
    scripts: bool,
    /// When set, jobs go to the desktop's worker, which fails to spool them with this message, or
    /// sends them when it is empty.
    spool_error: Option<&'static str>,
    /// How many times the printers were listed.
    lists: Rc<std::cell::Cell<usize>>,
}

impl PrintService for Spool {
    fn printers(&mut self) -> Vec<Printer> {
        self.lists.set(self.lists.get() + 1);
        self.names.borrow().iter().enumerate().map(|(i, name)| Printer::new(name.clone()).is_default(i == 0)).collect()
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.sent.borrow_mut().push((job.printer.map(str::to_string), job.title.to_string(), job.pdf.to_vec()));
        Ok(format!("Sent to {}", job.printer.unwrap_or("the default printer")))
    }

    fn scripts_may_print(&self) -> bool {
        self.scripts
    }

    fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
        let error = self.spool_error?;
        Some(std::sync::Arc::new(move |_| if error.is_empty() { Ok("Sent".to_string()) } else { Err(error.to_string()) }))
    }
}

/// An app in a window, with a document, a print service listing Office (the default) and Lab, and
/// no warning before a script runs.
fn print_app(scripts: bool) -> (VectorcraftApp, Sent, Rc<RefCell<Vec<String>>>) {
    let sent = Sent::default();
    let names = Rc::new(RefCell::new(vec!["Office".to_string(), "Lab".to_string()]));
    let spool = Spool { sent: sent.clone(), names: names.clone(), scripts, spool_error: None, lists: Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services { print: Some(Box::new(spool)), ..Default::default() }));
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.show_external_script_warning = false;
    (app, sent, names)
}

fn objects(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum()
}

/// Runs `source` as File › Scripts › Other Script… runs it, to its end.
fn run(app: &mut VectorcraftApp, source: &str) {
    menus::run_ui_command(app, "ui.runScript", &json!({ "source": source, "name": "p.js" })).unwrap().unwrap();
    for _ in 0..10_000 {
        script_runs::poll(app);
        if !app.session.script_running() {
            return;
        }
    }
    panic!("the script did not end");
}

const PRINT_TO_LAB: &str =
    "var o = new PrintOptions(); o.printerName = 'Lab'; app.activeDocument.print(o); vc.run('shape.rectangle', {x: 0, y: 0, width: 10, height: 10});";

fn asking(app: &VectorcraftApp) -> bool {
    is_open::<ScriptPrint>(app)
}

/// One pass of the dialog host at `time` with `events`, then the frame's pump → the texts drawn,
/// with where.
fn frame(app: &mut VectorcraftApp, time: f64, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
    fn texts(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0)));
    let raw = egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| dialogs.with(|host| host.run(ui)));
    out.textures_delta.clear();
    pump(app);
    let mut v = vec![];
    out.shapes.iter().for_each(|c| texts(&c.shape, &mut v));
    v
}

/// Where the button `label` was drawn: the last text that reads it (the heading reads Print too).
fn button(texts: &[(String, Rect)], label: &str) -> Pos2 {
    texts.iter().rev().find(|(t, _)| t.trim() == label).unwrap_or_else(|| panic!("no `{label}` in {texts:?}")).1.center()
}

/// A click of the primary button at `pos` from `time`: hover, press and release in frames of their
/// own, as a person's click comes.
fn click(app: &mut VectorcraftApp, time: f64, pos: Pos2) {
    let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for (i, event) in [egui::Event::PointerMoved(pos), press(true), press(false)].into_iter().enumerate() {
        frame(app, time + 0.01 * i as f64, vec![event]);
    }
}

/// A press of `key` with no modifiers at `time`, let go in a frame of its own, as a person lets go
/// of it.
fn key(app: &mut VectorcraftApp, time: f64, key: egui::Key) {
    let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    frame(app, time, vec![event(true)]);
    frame(app, time + 0.01, vec![event(false)]);
}

/// Draws the open question from `time` until it settles, then clicks its `label` button once
/// [`PRINT_ENABLE_DELAY_SECS`] have passed since it was first drawn.
fn click_after_delay(app: &mut VectorcraftApp, time: f64, label: &str) {
    frame(app, time, vec![]);
    frame(app, time + 0.1, vec![]);
    let later = time + PRINT_ENABLE_DELAY_SECS + 0.1;
    let pos = button(&frame(app, later, vec![]), label);
    click(app, later + 0.1, pos);
}

/// The job is sent after the run's changes are kept, once, and only when the person at the
/// keyboard clicks Print: Print from automation is refused and the question opens again, and
/// `ui.dialog.set` and `ui.dialog.confirm` cannot print.
#[test]
fn a_scripts_print_job_is_sent_only_when_the_person_clicks_print() {
    let (mut app, sent, _) = print_app(true);
    run(&mut app, PRINT_TO_LAB);
    assert_eq!(objects(&app), 1, "the run's changes are kept");
    assert!(asking(&app));
    assert!(sent.borrow().is_empty(), "nothing is sent before the person answers");
    let jobs = fields(&app, PRINT_KIND)["jobs"].clone();
    assert_eq!(jobs[0]["printer"], "Lab");
    assert_eq!(jobs.as_array().map(Vec::len), Some(1));
    for (field, value) in [("jobs", json!([])), ("printer", json!("Office"))] {
        let e = set(&app, PRINT_KIND, field, value).unwrap_err();
        assert!(e.contains(&format!("unknown field `{field}`")), "{field}: {e}");
    }
    assert_eq!(set(&app, PRINT_KIND, "answer", json!("print")).unwrap_err(), PRINT_BY_PERSON);
    assert!(!confirm(&mut app, PRINT_KIND), "confirm takes only Cancel");
    assert!(asking(&app), "the question stays open");
    // A Print that a pass automation drove gave.
    script_run::with_host(&app, |host, ctx| host.cancel::<ScriptPrint>(ctx)).unwrap();
    let _ = script_run::with_host(&app, |host, _| host.take::<ScriptPrint>());
    app.ui.answering_control = true;
    script_run::settle_print(&mut app, DialogResult::Ok(PrintAnswer { print: true }));
    app.ui.answering_control = false;
    assert_eq!(app.ui.status, PRINT_BY_PERSON);
    assert!(asking(&app), "the question opens again");
    assert!(sent.borrow().is_empty());
    click_after_delay(&mut app, 10.0, "Print");
    assert!(!asking(&app));
    {
        let sent = sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0.as_deref(), Some("Lab"));
        assert!(sent[0].2.starts_with(b"%PDF"));
    }
    assert_eq!(app.ui.status, "Sent to Lab");
    for _ in 0..5 {
        script_runs::poll(&mut app);
    }
    assert_eq!(sent.borrow().len(), 1, "a job is sent once");
    assert!(!asking(&app));
}

/// A palette an earlier run left open beside the documents does not keep the question from opening.
#[test]
fn the_question_opens_while_a_palette_is_open() {
    let (mut app, sent, _) = print_app(true);
    run(&mut app, "#targetengine tools\nvar p = new Window('palette', 'Tools'); p.add('button', undefined, 'Go'); p.show();");
    let ctx = app.ui_ctx.clone().unwrap();
    crate::script_palettes::show(&mut app, &ctx);
    assert!(is_open::<PaletteWindow>(&app), "the palette stays open after its run");
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app), "the question opens beside the palette");
    assert!(is_open::<PaletteWindow>(&app), "the palette stays open");
    assert!(sent.borrow().is_empty(), "nothing is sent before the person answers");
}

/// Enter does not print, and Print takes no click until [`PRINT_ENABLE_DELAY_SECS`] after the
/// question was first drawn; a click after that prints.
#[test]
fn enter_or_an_early_click_does_not_print() {
    let (mut app, sent, _) = print_app(true);
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    frame(&mut app, 10.0, vec![]);
    frame(&mut app, 10.05, vec![]);
    let pos = button(&frame(&mut app, 10.1, vec![]), "Print");
    click(&mut app, 10.2, pos);
    assert!(asking(&app), "an early click");
    for time in [10.3, 10.4] {
        key(&mut app, time, egui::Key::Enter);
        assert!(asking(&app), "at {time}");
    }
    let later = 10.0 + PRINT_ENABLE_DELAY_SECS + 0.1;
    for time in [later, later + 0.1] {
        key(&mut app, time, egui::Key::Enter);
        assert!(asking(&app), "Enter at {time}");
    }
    // Tab gives a button the keyboard focus: Enter on it does not print either.
    key(&mut app, later + 0.15, egui::Key::Tab);
    key(&mut app, later + 0.17, egui::Key::Enter);
    assert!(asking(&app), "Enter on the focused button");
    // Nor does an Enter pressed and let go within one frame.
    let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    frame(&mut app, later + 0.185, vec![enter(true), enter(false)]);
    assert!(asking(&app), "Enter pressed and let go in one frame");
    assert!(sent.borrow().is_empty(), "nothing is sent");
    // The question has settled where it stays; Print is clicked there.
    let pos = button(&frame(&mut app, later + 0.19, vec![]), "Print");
    click(&mut app, later + 0.2, pos);
    assert!(!asking(&app));
    assert_eq!(sent.borrow().len(), 1);
}

/// While a text field has the keyboard when the run ends, the question waits, and nothing is sent;
/// it opens at the first poll after the field lets the keyboard go.
#[test]
fn the_print_question_waits_while_a_text_field_has_the_keyboard() {
    let (mut app, sent, _) = print_app(true);
    let ctx = app.ui_ctx.clone().unwrap();
    let id = egui::Id::unique("script-print-typing");
    let mut text = String::new();
    let mut draw = |time: f64, focus: bool| {
        let raw = egui::RawInput { time: Some(time), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut text).id(id));
            if focus {
                r.request_focus();
            }
        });
        out.textures_delta.clear();
    };
    draw(1.0, true);
    draw(1.1, false);
    assert!(ctx.text_edit_focused());
    run(&mut app, PRINT_TO_LAB);
    for _ in 0..3 {
        script_runs::poll(&mut app);
    }
    assert!(!asking(&app), "the question waits");
    assert!(app.session.script_prints_waiting(), "the job waits");
    ctx.memory_mut(|m| m.surrender_focus(id));
    script_runs::poll(&mut app);
    assert!(asking(&app));
    assert!(sent.borrow().is_empty());
}

/// Text the run gives back to the Type tool is not being typed, so the question opens as the run
/// ends. A key the person presses in the text before the question can open keeps it waiting, also
/// with the caret back where the run left it, and so does a Copy of the text.
#[test]
fn the_print_question_opens_over_text_the_run_left_in_edit() {
    for used in ["", "keys", "copy"] {
        let (mut app, sent, _) = print_app(true);
        let id = app.session.execute("text.create", &json!({"x": 20, "y": 80, "text": "one two", "size": 12})).unwrap()["id"].clone();
        app.session.select_tool("type", vectorcraft_engine::ViewInfo::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
        menus::run_ui_command(&mut app, "ui.runScript", &json!({"source": "app.activeDocument.print();", "name": "p.js"})).unwrap().unwrap();
        // The slices without the frame's poll, so the person can type before the question opens.
        (0..10_000).find(|_| {
            app.session.script_pump();
            !app.session.script_running()
        });
        assert!(app.session.script_prints_waiting());
        assert_eq!(app.session.tool_options()["editing"], id);
        let left = app.session.tool_options();
        match used {
            "keys" => {
                for key in [vectorcraft_tools::ToolKey::Left, vectorcraft_tools::ToolKey::Right] {
                    let mods = vectorcraft_tools::Mods { shift: true, ..Default::default() };
                    app.session.tool_key(key, mods, vectorcraft_engine::ViewInfo::default()).unwrap();
                }
            }
            "copy" => assert!(crate::panels::character::text_copy(&mut app, false)),
            _ => {}
        }
        for key in ["anchor", "caret"] {
            assert_eq!(app.session.tool_options()[key], left[key], "{used}: the {key} is where the run left it");
        }
        script_runs::poll(&mut app);
        assert!(!asking(&app), "{used}: the text takes the frame's input first");
        let ctx = app.ui_ctx.clone().unwrap();
        script_run::ask_print_over_text(&mut app, &ctx);
        assert_eq!(asking(&app), used.is_empty(), "{used}");
        assert!(sent.borrow().is_empty());
    }
}

/// A character typed in the frame the question could open in goes to the text the run left in edit, and the
/// question waits: the frame draws the canvas before it asks. Input that leaves the text as it was holds
/// the question back for its own frame, and a window that is minimized asks although it draws no canvas.
#[test]
fn input_in_the_frame_the_print_question_could_open_in_goes_to_the_text() {
    let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    // The input, whether the window is minimized, the text after the frame, and whether the question is open
    // after that frame and after one without input. The pointer button is still held in that one.
    let status_bar = Pos2::new(4.0, 796.0);
    let held = egui::Event::PointerButton { pos: status_bar, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
    for (events, minimized, text, now, next) in [
        (vec![egui::Event::PointerMoved(status_bar), held], false, "one two", false, false),
        (vec![], false, "one two", true, true),
        (vec![], true, "one two", true, true),
        (vec![egui::Event::Text("a".into())], false, "a two", false, false),
        // The A key also chooses a tool, which would end the edit. A browser sends the text before its key.
        (vec![key(egui::Key::A, true), egui::Event::Text("a".into()), key(egui::Key::A, false)], false, "a two", false, false),
        (vec![egui::Event::Text("a".into()), key(egui::Key::A, true), key(egui::Key::A, false)], false, "a two", false, false),
        (vec![egui::Event::Text("a".into()), key(egui::Key::Backspace, true), egui::Event::Text("b".into())], false, "b two", false, false),
        (vec![key(egui::Key::A, false)], false, "one two", false, true),
        (vec![key(egui::Key::Escape, true)], false, "one two", false, true),
    ] {
        let (mut app, sent, _) = print_app(true);
        let ctx = app.ui_ctx.clone().unwrap();
        let mut time = 0.0;
        let mut frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>, minimized: bool| {
            time += 0.1;
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
            let mut raw = egui::RawInput { screen_rect: Some(rect), time: Some(time), events, ..Default::default() };
            raw.viewports.entry(egui::ViewportId::ROOT).or_default().minimized = Some(minimized);
            if minimized {
                crate::testing::part_frame(app, &ctx, raw, |app, ui| app.tick(ui.ctx()));
            } else {
                crate::testing::app_frame(app, &ctx, raw);
            }
        };
        let id = app.session.execute("text.create", &json!({"x": 20, "y": 80, "text": "one two", "size": 12})).unwrap()["id"].clone();
        app.session.select_tool("type", vectorcraft_engine::ViewInfo::default()).unwrap();
        frame(&mut app, vec![], false);
        frame(&mut app, vec![], false);
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
        menus::run_ui_command(&mut app, "ui.runScript", &json!({"source": "app.activeDocument.print();", "name": "p.js"})).unwrap().unwrap();
        (0..10_000).find(|_| {
            app.session.script_pump();
            !app.session.script_running()
        });
        assert!(app.session.script_prints_waiting());
        frame(&mut app, events.clone(), minimized);
        app.session.keep_typing().unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.story_text(vectorcraft_doc::NodeId(id.as_u64().unwrap())), text, "{events:?}");
        assert_eq!(asking(&app), now, "{events:?} {minimized}");
        frame(&mut app, vec![], minimized);
        assert_eq!(asking(&app), next, "{events:?} {minimized}");
        assert!(sent.borrow().is_empty());
    }
}

/// Cmd and Alt held (Ctrl and Alt off macOS).
fn cmd_alt() -> egui::Modifiers {
    craft::keymap::Mods::CMD.to_egui(crate::keymap::platform()) | egui::Modifiers::ALT
}

/// A press and release of `key` with `modifiers` held, and the text its press types.
fn tap(key: egui::Key, modifiers: egui::Modifiers, text: Option<&str>) -> Vec<egui::Event> {
    use egui::Event;
    let event = |pressed| Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
    let mut events = vec![Event::ModifiersChanged(modifiers), event(true)];
    events.extend(text.map(|text| Event::Text(text.into())));
    events.extend([event(false), Event::ModifiersChanged(egui::Modifiers::NONE)]);
    events
}

/// A press or release of the right Alt key with Cmd and Alt held.
fn right_alt(pressed: bool) -> egui::Event {
    let key = egui::Key::AltRight;
    egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers: cmd_alt() }
}

/// An app whose script left "one two" in edit with "one" selected, after the frame that gets `events`, and the text's id.
/// `after_pass` runs at the end of each pass of that frame.
fn frame_of_first_text(events: Vec<egui::Event>, mut after_pass: impl FnMut(&VectorcraftApp, &egui::Context)) -> (VectorcraftApp, u64) {
    let (mut app, _, _) = print_app(true);
    let ctx = app.ui_ctx.clone().unwrap();
    let input = |time: f64, events| {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0));
        egui::RawInput { screen_rect: Some(rect), time: Some(time), events, ..Default::default() }
    };
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 80, "text": "one two", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.session.select_tool("type", vectorcraft_engine::ViewInfo::default()).unwrap();
    crate::testing::app_frame(&mut app, &ctx, input(0.1, vec![]));
    crate::testing::app_frame(&mut app, &ctx, input(0.2, vec![]));
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
    menus::run_ui_command(&mut app, "ui.runScript", &json!({"source": "app.activeDocument.print();", "name": "p.js"})).unwrap().unwrap();
    (0..10_000).find(|_| {
        app.session.script_pump();
        !app.session.script_running()
    });
    assert!(app.session.script_left_text(), "{events:?}: the run left its type in edit");
    crate::testing::part_frame(&mut app, &ctx, input(0.3, events), |app, ui| {
        app.tick(ui.ctx());
        app.ui(ui);
        after_pass(app, ui.ctx());
    });
    (app, id)
}

/// A chord that waits until the frame that types the first text ends is still told from AltGr by the right Alt key's
/// state at its place, also when another chord ran the pass again and the key was released in the frame.
#[test]
fn the_right_alt_state_of_the_first_typed_text_outlasts_its_pass() {
    use craft::keymap::{CommandRef, Mods};
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    use egui::{Key, Modifiers};
    // Cmd+Alt+Y is Pixel Preview: it runs in the first pass, which is then discarded.
    let events = [
        tap(Key::A, Modifiers::NONE, Some("a")),
        tap(Key::Y, cmd_alt(), None),
        vec![right_alt(true)],
        tap(Key::U, cmd_alt(), None),
        vec![right_alt(false)],
    ];
    let mut passes = vec![];
    let (mut app, _) = frame_of_first_text(events.concat(), |app, ctx| {
        passes.push((craft::ui::runtime::keys::pass_events(ctx).len(), app.canvas.typed_first_text.clone()));
    });
    assert!(app.ui.view.pixel_preview);
    let [(first, _), .., (last, kept)] = &passes[..] else { panic!("the pass did not run again") };
    assert!(*first > 0);
    assert_eq!(*last, 0, "the pass that ran again has no events");
    let kept = kept.as_ref().unwrap();
    let [(down, true), (up, false)] = kept.changes[..] else { panic!("{kept:?}") };
    // The chord waits as in a browser on Windows, where AltGr comes as Ctrl and Alt held, and as in a desktop window.
    let ctx = app.ui_ctx.clone().unwrap();
    for (as_ctrl_alt, place, runs) in [(true, down, true), (true, down + 1, false), (true, up + 1, true), (false, down + 1, true)] {
        app.canvas.typed_first_text = Some(crate::shortcuts::RightAlt { as_ctrl_alt, ..kept.clone() });
        let mods = Mods { alt: true, ..Mods::CMD };
        let mut chord = Fired::new(CommandRef::new("view.pixelPreview"), FireSource::Key, FirePhase::Press, 0.3).mods(mods);
        chord.place = Some(place);
        let before = app.ui.view.pixel_preview;
        let mut out = craft::ui::runtime::frame::take_output(&ctx);
        out.fired.push(chord);
        let _ = app.frame_input(out);
        assert_eq!(app.ui.view.pixel_preview != before, runs, "{as_ctrl_alt} {place}: {kept:?}");
    }
}

/// In the frame that types the first text in the type a run left in edit, a Cmd+Alt chord (Ctrl+Alt off macOS) runs its
/// command, whether it comes before or after the text. A character typed with AltGr goes to the type and runs nothing,
/// and so does a key with Alt alone.
#[test]
fn a_command_chord_with_alt_runs_in_the_frame_of_the_first_typed_text() {
    use egui::{Key, Modifiers};
    let none = Modifiers::NONE;
    let cmd_alt = cmd_alt();
    // Cmd+Alt+Y is Pixel Preview, and nothing is bound to Cmd+Alt+U.
    let mut cases = vec![
        ([tap(Key::A, none, Some("a")), tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::Y, cmd_alt, None), tap(Key::A, none, Some("a"))].concat(), "a two", true),
        // A desktop window reports AltGr as no modifier.
        (tap(Key::E, none, Some("\u{20ac}")), "\u{20ac} two", false),
        (tap(Key::U, cmd_alt, Some("\u{fc}")), "\u{fc} two", false),
        // On the desktop, a command chord can use the right Alt key.
        ([tap(Key::A, none, Some("a")), vec![right_alt(true)], tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::A, none, Some("a")), vec![right_alt(true), right_alt(false)], tap(Key::Y, cmd_alt, None)].concat(), "a two", true),
        ([tap(Key::A, none, Some("a")), tap(Key::Y, cmd_alt, None), vec![right_alt(true), right_alt(false)]].concat(), "a two", true),
        ([tap(Key::A, none, Some("a")), tap(Key::P, Modifiers::ALT, None)].concat(), "a two", false),
    ];
    if !crate::keymap::platform().is_mac() {
        // The text that comes with a chord that runs is the chord's, as in every other frame.
        cases.push(([tap(Key::Y, cmd_alt, Some("\u{fd}")), tap(Key::A, none, Some("a"))].concat(), "a two", true));
    }
    for (events, text, runs) in cases {
        let (mut app, id) = frame_of_first_text(events.clone(), |_, _| {});
        assert_eq!(app.ui.view.pixel_preview, runs, "{events:?}");
        assert_eq!(app.session.tool_id(), "type", "{events:?}");
        app.session.keep_typing().unwrap();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.story_text(vectorcraft_doc::NodeId(id)), text, "{events:?}");
    }
}

/// A palette's click waits while the last run's print jobs wait for their answer, and runs after it.
#[test]
fn a_palette_click_waits_for_the_answer_to_the_last_runs_print_jobs() {
    let (mut app, _, _) = print_app(true);
    run(
        &mut app,
        "#targetengine tools\nvar p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go'); \
         go.onClick = function () { vc.log('clicked'); }; p.show();",
    );
    let id = app.session.script_palettes()[0].id;
    run(&mut app, PRINT_TO_LAB);
    assert!(app.session.script_prints_waiting() || asking(&app), "the jobs wait for their answer");
    app.session.script_palette_event(id, vectorcraft_engine::script::UiEvent::Click(1)).unwrap();
    for _ in 0..5 {
        script_runs::poll(&mut app);
    }
    assert!(!app.session.script_running(), "the palette's run does not start while the jobs wait");
    assert_eq!(app.session.script_palette_events_waiting(), 1);
    cancel(&mut app, PRINT_KIND);
    script_runs::poll(&mut app);
    assert_eq!(app.session.script_palette_events_waiting(), 0, "the click's run starts once the jobs are answered");
    for _ in 0..10_000 {
        if !app.session.script_running() {
            break;
        }
        script_runs::poll(&mut app);
    }
    assert!(!app.session.script_running(), "the click's run ends");
    let report = app.session.script_report().expect("the click's run reports");
    assert_eq!(report["log"], serde_json::json!(["clicked"]), "the click's handler ran: {report}");
}

/// Cancel, from anyone, drops the jobs and keeps the run's changes.
#[test]
fn cancel_drops_a_scripts_print_jobs_and_keeps_its_changes() {
    let (mut app, sent, _) = print_app(true);
    run(&mut app, &format!("app.activeDocument.print(); {PRINT_TO_LAB}"));
    assert_eq!(app.session.script_prints().len(), 2);
    cancel(&mut app, PRINT_KIND);
    assert!(!asking(&app));
    assert!(!app.session.script_prints_waiting());
    assert_eq!(app.ui.status, PRINTS_DROPPED);
    script_runs::poll(&mut app);
    assert!(!asking(&app), "the question does not come back");
    assert!(sent.borrow().is_empty());
    assert_eq!(objects(&app), 1);
    // `answer: "cancel"` with `ui.dialog.confirm` does the same.
    run(&mut app, PRINT_TO_LAB);
    set(&app, PRINT_KIND, "answer", json!("cancel")).unwrap();
    assert!(confirm(&mut app, PRINT_KIND));
    assert!(!asking(&app));
    assert!(!app.session.script_prints_waiting());
    // The Cancel button, at once or later, does the same.
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    frame(&mut app, 10.0, vec![]);
    let pos = button(&frame(&mut app, 10.1, vec![]), "Cancel");
    click(&mut app, 10.2, pos);
    assert!(!asking(&app));
    assert!(!app.session.script_prints_waiting());
    assert_eq!(app.ui.status, PRINTS_DROPPED);
    // The app draws on: the closed question's layer is gone by the next frame.
    frame(&mut app, 10.3, vec![]);
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    click_after_delay(&mut app, 20.0, "Cancel");
    assert!(!asking(&app));
    assert!(!app.session.script_prints_waiting());
    assert!(sent.borrow().is_empty());
    assert_eq!(objects(&app), 4);
}

/// A run that fails asks nothing and sends nothing; a printer that went away before Print is
/// refused and no job is sent.
#[test]
fn a_failed_run_or_a_printer_that_went_away_sends_nothing() {
    let (mut app, sent, names) = print_app(true);
    run(&mut app, &format!("{PRINT_TO_LAB} throw new Error('late');"));
    assert!(!asking(&app));
    assert!(!app.session.script_prints_waiting());
    assert_eq!(objects(&app), 0);
    run(&mut app, &format!("app.activeDocument.print(); {PRINT_TO_LAB}"));
    assert!(asking(&app));
    names.borrow_mut().retain(|n| n != "Lab");
    click_after_delay(&mut app, 10.0, "Print");
    assert_eq!(app.ui.status, "The printer Lab is no longer installed: the script's print jobs were not sent");
    assert!(sent.borrow().is_empty(), "neither job is sent");
    assert!(!asking(&app));
}

/// An app whose script print jobs go to the desktop's worker, which fails with `error` (or sends
/// them when it is empty).
fn worker_print_app(error: &'static str) -> VectorcraftApp {
    let spool = Spool {
        sent: Sent::default(),
        names: Rc::new(RefCell::new(vec!["Office".to_string(), "Lab".to_string()])),
        scripts: true,
        spool_error: Some(error),
        lists: Default::default(),
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services { print: Some(Box::new(spool)), ..Default::default() }));
    app.services.write_shared = Some(std::sync::Arc::new(|_, _| Ok(())));
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.show_external_script_warning = false;
    app
}

/// A job the desktop's worker fails to spool is reported even when another line, such as the next
/// queued script's, took the status bar while the worker ran.
#[test]
fn a_spool_failure_shows_after_a_later_status_line() {
    let mut app = worker_print_app("The printer Lab is offline");
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    click_after_delay(&mut app, 10.0, "Print");
    app.status("The next script ran");
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains("The printer Lab is offline"), "{}", app.ui.status);
}

/// A later batch the worker sent does not replace an earlier batch's failure in the status bar.
#[test]
fn a_sent_batch_does_not_hide_an_earlier_spool_failure() {
    let mut app = worker_print_app("");
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    click_after_delay(&mut app, 10.0, "Print");
    app.status("Printing from a script failed: The printer Office is offline");
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains("The printer Office is offline"), "{}", app.ui.status);
}

/// A spool failure stays visible while the next batch is approved and printing, and that batch
/// clears it once the worker sends it without a new failure.
#[test]
fn a_batch_submitted_after_a_spool_failure_does_not_hide_it() {
    let mut app = worker_print_app("The printer Lab is offline");
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 10.0, "Print");
    run(&mut app, PRINT_TO_LAB);
    assert!(asking(&app));
    crate::background::wait_all(&mut app);
    let failure = app.ui.status.clone();
    assert!(failure.contains("The printer Lab is offline"), "{failure}");
    assert!(asking(&app));
    app.services.print = worker_print_app("").services.print;
    click_after_delay(&mut app, 20.0, "Print");
    assert!(!asking(&app));
    assert!(!app.background.jobs.is_empty(), "the next batch was submitted");
    assert_eq!(app.ui.status, "Printing from a script…");
    assert_eq!(app.ui.status_notes, Some((failure.clone(), vec![failure.clone()])), "the failure stays while the batch prints");
    crate::background::wait_all(&mut app);
    assert!(!app.ui.status.contains("offline"), "{}", app.ui.status);
    assert!(!app.ui.status.is_empty());
    assert_eq!(app.ui.status_notes, None);
}

/// A batch that is sent clears only the failures reported before it was submitted: the same
/// failure reported again since then stays in the status bar and its hover notes.
#[test]
fn a_repeated_spool_failure_keeps_its_own_hover_note() {
    let mut app = worker_print_app("The printer Lab is offline");
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 10.0, "Print");
    crate::background::wait_all(&mut app);
    crate::print::send_script_prints(&mut app, Vec::new()).unwrap();
    let earlier_batch = std::mem::take(&mut app.background);
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 20.0, "Print");
    crate::background::wait_all(&mut app);
    app.background = earlier_batch;
    crate::background::wait_all(&mut app);
    let failure = app.ui.status.clone();
    assert!(failure.contains("The printer Lab is offline"), "{failure}");
    let notes = &app.ui.status_notes.as_ref().unwrap().1;
    assert_eq!(notes.iter().filter(|n| **n == failure).count(), 1, "{notes:?}");
    assert_eq!(app.ui.script_print_failure_notes.len(), 1);
}

/// Two batches sent after a spool failure keep the other hover notes the failure shared, such as a
/// startup script's error, once the first batch has cleared the failure.
#[test]
fn queued_sent_batches_keep_other_hover_notes() {
    let mut app = worker_print_app("The printer Lab is offline");
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 10.0, "Print");
    crate::background::wait_all(&mut app);
    let failure = app.ui.status.clone();
    assert!(failure.contains("The printer Lab is offline"), "{failure}");
    let startup = "The startup script b.jsx failed".to_string();
    let tracked = app.ui.script_print_failure_notes.clone();
    crate::io::show_with_notes(&mut app, failure.clone(), vec![failure.clone(), startup.clone()]);
    app.ui.script_print_failure_notes = tracked;
    app.services.print = worker_print_app("").services.print;
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 20.0, "Print");
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 30.0, "Print");
    assert_eq!(app.background.jobs.len(), 2, "both batches are queued");
    crate::background::wait_all(&mut app);
    assert!(!app.ui.status.contains("offline"), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().expect("the startup error stays in the hover notes");
    assert_eq!(status, &app.ui.status, "the hover notes match the displayed status");
    assert_eq!(notes, &vec!["Sent".to_string(), startup], "the second batch's note replaces the first's");
}

/// A batch that clears a spool failure replaces the note of the batch sent before the failure,
/// so the hover notes hold one receipt.
#[test]
fn a_batch_that_clears_a_failure_replaces_the_earlier_receipt() {
    let mut app = worker_print_app("The printer Lab is offline");
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 10.0, "Print");
    crate::background::wait_all(&mut app);
    let failure = app.ui.status.clone();
    let startup = "The startup script b.jsx failed".to_string();
    let tracked = app.ui.script_print_failure_notes.clone();
    crate::io::show_with_notes(&mut app, failure.clone(), vec![failure, startup.clone()]);
    app.ui.script_print_failure_notes = tracked;
    app.services.print = worker_print_app("").services.print;
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 20.0, "Print");
    app.services.print = worker_print_app("The printer Lab is offline").services.print;
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 30.0, "Print");
    assert_eq!(app.background.jobs.len(), 2, "both batches are queued");
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains("The printer Lab is offline"), "{}", app.ui.status);
    let (_, notes) = app.ui.status_notes.as_mut().expect("the failure keeps the other hover notes");
    assert_eq!(notes.get(1..), Some(&["Sent".to_string(), startup.clone()][..]), "{notes:?}");
    let earlier = "Sent to Lab earlier".to_string();
    notes[1] = earlier.clone();
    app.ui.script_print_receipt = Some(earlier);
    app.services.print = worker_print_app("").services.print;
    run(&mut app, PRINT_TO_LAB);
    click_after_delay(&mut app, 40.0, "Print");
    crate::background::wait_all(&mut app);
    assert!(!app.ui.status.contains("offline"), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().expect("the startup error stays in the hover notes");
    assert_eq!(status, &app.ui.status);
    assert_eq!(notes, &vec!["Sent".to_string(), startup], "one receipt, from the last batch");
}

/// A spool failure keeps the startup scripts' errors in the status bar's hover notes.
#[test]
fn a_spool_failure_does_not_hide_a_later_startup_script_failure() {
    let mut app = worker_print_app("The printer Lab is offline");
    app.session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
    let dir = std::env::temp_dir().join(format!("vc-script-print-startup-failure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jsx"), PRINT_TO_LAB).unwrap();
    let authored = "a new document has no artboard";
    std::fs::write(dir.join("b.jsx"), format!("throw new Error({authored:?});")).unwrap();
    app.session.attach_startup_scripts_dir(dir.clone());
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": "vc.log(1);", "name": "chosen" })).unwrap().unwrap();
    for _ in 0..10_000 {
        script_runs::poll(&mut app);
        if asking(&app) {
            break;
        }
    }
    assert!(asking(&app));
    click_after_delay(&mut app, 10.0, "Print");
    for _ in 0..10_000 {
        script_runs::poll(&mut app);
        if !app.session.script_running() {
            break;
        }
    }
    assert!(!app.session.script_running());
    assert!(app.ui.startup_notes.is_empty(), "the startup round ended");
    assert!(app.ui.status.contains(authored), "{}", app.ui.status);
    let startup_notes = app.ui.status_notes.as_ref().unwrap().1.clone();
    crate::background::wait_all(&mut app);
    assert!(app.ui.status.contains("The printer Lab is offline"), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().unwrap();
    assert_eq!(status, &app.ui.status, "the hover notes match the displayed status");
    assert!(notes.len() > 1, "the hover lists both failures");
    assert!(notes.contains(status));
    assert!(startup_notes.iter().all(|note| notes.contains(note)), "{notes:?}");
    use crate::i18n::LangExt as _;
    let swedish = crate::i18n::Lang::from_code("sv").expect("Swedish is bundled");
    assert_ne!(crate::i18n::message(swedish, authored), authored);
    let index = notes.iter().position(|note| note.contains(authored)).expect("the hover keeps the startup note");
    let protected = app.ui.status_startup_note_text[index].as_ref().expect("the print failure keeps the retained note's metadata");
    let displayed = protected.localized(swedish, &notes[index]);
    assert!(displayed.contains(authored) && !displayed.contains("(thrown)"), "{displayed}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a service that lets scripts print (the web's), or without any, printing to a printer
/// from a script throws and nothing is asked or sent.
#[test]
fn a_script_cannot_print_to_a_printer_without_a_service_that_allows_it() {
    let (mut app, sent, _) = print_app(false);
    run(&mut app, PRINT_TO_LAB);
    assert!(app.ui.status.contains("Printing to a printer is not available here"), "{}", app.ui.status);
    assert!(!asking(&app));
    assert!(sent.borrow().is_empty());
    let mut bare = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    bare.run("file.new", json!({})).unwrap();
    bare.session.prefs.show_external_script_warning = false;
    run(&mut bare, "vc.log(app.printerList.length);");
    assert!(bare.ui.status.contains("Application.printerList is not available here"), "{}", bare.ui.status);
    // A run the app started lists the service's printers; a later run without one does not.
    let (mut app, _, _) = print_app(true);
    run(&mut app, "var l = app.printerList; vc.log([l.length, l[0].name, l[1].name]);");
    assert_eq!(app.session.script_report().unwrap()["log"], json!([[2, "Office", "Lab"]]));
    assert!(app.session.script_printers.is_none());
    // A run that does not start leaves no list behind for a later one.
    assert!(app.run("script.run", json!({"source": "1", "path": "x.js"})).is_err());
    assert!(app.session.script_printers.is_none());
}

/// With startup scripts on, the chosen script starts after them, in a later frame, and still lists
/// the service's printers: its job asks the person as it does without startup scripts.
#[test]
fn a_script_chosen_after_startup_scripts_may_print() {
    let (mut app, sent, _) = print_app(true);
    app.session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
    let dir = std::env::temp_dir().join(format!("vc-script-print-startup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jsx"), "vc.log(1);").unwrap();
    app.session.attach_startup_scripts_dir(dir.clone());
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    run(&mut app, PRINT_TO_LAB);
    assert!(!app.ui.status.contains("not available here"), "{}", app.ui.status);
    assert_eq!(objects(&app), 1, "the chosen script ran");
    assert!(asking(&app), "its job waits for the person");
    assert!(app.session.script_printers.is_none());
    assert!(sent.borrow().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The startup scripts run at launch do not list the printers, so the first window does not wait
/// on the print service.
#[test]
fn the_startup_scripts_at_launch_list_no_printers() {
    let lists: Rc<std::cell::Cell<usize>> = Default::default();
    let spool = Spool {
        sent: Sent::default(),
        names: Rc::new(RefCell::new(vec!["Office".to_string()])),
        scripts: true,
        spool_error: None,
        lists: lists.clone(),
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services { print: Some(Box::new(spool)), ..Default::default() }));
    app.session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
    let dir = std::env::temp_dir().join(format!("vc-script-print-launch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jsx"), "vc.log(1);").unwrap();
    app.session.attach_startup_scripts_dir(dir.clone());
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    script_runs::run_at_launch(&mut app);
    assert!(app.session.script_running(), "the startup script started: {}", app.ui.status);
    assert_eq!(lists.get(), 0, "the printers were not listed");
    assert!(app.queued_script_printers.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A startup script's jobs are asked about before the chosen script starts, so that script may
/// print too.
#[test]
fn a_startup_scripts_jobs_are_asked_about_before_the_chosen_script_starts() {
    let (mut app, sent, _) = print_app(true);
    app.session.set_script_listing_clock(vectorcraft_engine::script::folder::Clock::Fixed(std::time::Duration::ZERO));
    let dir = std::env::temp_dir().join(format!("vc-script-print-startup-jobs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jsx"), "var o = new PrintOptions(); o.printerName = 'Office'; app.activeDocument.print(o);").unwrap();
    app.session.attach_startup_scripts_dir(dir.clone());
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    menus::run_ui_command(&mut app, "ui.runScript", &json!({ "source": PRINT_TO_LAB, "name": "p.js" })).unwrap().unwrap();
    script_run::with_host(&app, |host, _| host.open(script_run::RunQuestion(craft::ui::dialog::StandardPrompt::custom("Blocked")))).unwrap();
    for _ in 0..10_000 {
        script_runs::poll(&mut app);
        if app.session.script_prints_waiting() {
            break;
        }
    }
    assert!(app.session.script_prints_waiting());
    assert!(!asking(&app), "the print question waits for the other dialog");
    script_runs::poll(&mut app);
    assert!(script_runs::waiting_for_print(&app));
    assert!(app.session.script_running() && app.session.script_name().is_none(), "the chosen script waits under another dialog");
    assert_eq!(objects(&app), 0);
    script_run::forget::<script_run::RunQuestion>(&app);
    let ctx = app.ui_ctx.clone().unwrap();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = craft::ui::dialog::JobProgress::new("Placing", "Reading").show(ui);
    });
    out.textures_delta.clear();
    assert!(app.any_dialog_open());
    assert!(!app.asking_dialog_open());
    script_runs::poll(&mut app);
    assert!(asking(&app), "the startup script's job is asked about");
    assert!(app.session.script_running() && app.session.script_name().is_none(), "the chosen script waits");
    click_after_delay(&mut app, 10.0, "Print");
    assert_eq!(sent.borrow().iter().map(|(p, ..)| p.clone()).collect::<Vec<_>>(), [Some("Office".to_string())]);
    for _ in 0..10_000 {
        script_runs::poll(&mut app);
        if !app.session.script_running() {
            break;
        }
    }
    assert!(!app.session.script_running());
    assert_eq!(objects(&app), 1, "the chosen script ran: {}", app.ui.status);
    script_runs::poll(&mut app);
    assert!(asking(&app), "the chosen script's job is asked about");
    assert!(app.queued_script_printers.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Space on Print, once Tab gave it the keyboard focus after [`PRINT_ENABLE_DELAY_SECS`], prints:
/// a keyboard user can approve the jobs without a mouse.
#[test]
fn space_on_the_focused_print_button_prints() {
    let (mut app, sent, _) = print_app(true);
    run(&mut app, PRINT_TO_LAB);
    frame(&mut app, 10.0, vec![]);
    let later = 10.0 + PRINT_ENABLE_DELAY_SECS + 0.1;
    frame(&mut app, later, vec![]);
    key(&mut app, later + 0.1, egui::Key::Tab);
    key(&mut app, later + 0.2, egui::Key::Space);
    assert!(!asking(&app));
    assert_eq!(sent.borrow().len(), 1);
}

/// The first Tab gives Print the keyboard focus on every OS the footer orders its buttons for:
/// Enter on it leaves the question open, and Space on it prints.
#[test]
fn tab_reaches_print_first_on_every_os() {
    use craft::host::target::Os;
    for os in [Os::Windows, Os::Mac, Os::Linux] {
        for (press, prints) in [(egui::Key::Enter, false), (egui::Key::Space, true)] {
            let (mut app, sent, _) = print_app(true);
            craft::ui::testing::windows::set_os(&app.ui_ctx.clone().unwrap(), os);
            run(&mut app, PRINT_TO_LAB);
            frame(&mut app, 10.0, vec![]);
            let later = 10.0 + PRINT_ENABLE_DELAY_SECS + 0.1;
            frame(&mut app, later, vec![]);
            key(&mut app, later + 0.1, egui::Key::Tab);
            key(&mut app, later + 0.2, press);
            assert_eq!(asking(&app), !prints, "{press:?} after Tab on {os:?}");
            assert_eq!(sent.borrow().len(), usize::from(prints), "{press:?} after Tab on {os:?}");
        }
    }
}
