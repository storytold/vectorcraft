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
    let services = Services { print: Some(Box::new(spool)), ..crate::tests_sysclip::fake_clipboard_services() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.show_external_script_warning = false;
    (app, sent, names)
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
/// `after_pass` runs at the end of each pass of that frame. `shortcut` is a command and the shortcut set for it.
fn frame_of_first_text(
    shortcut: Option<(&str, &str)>,
    events: Vec<egui::Event>,
    mut after_pass: impl FnMut(&VectorcraftApp, &egui::Context),
) -> (VectorcraftApp, u64) {
    let (mut app, _, _) = print_app(true);
    if let Some((command, keys)) = shortcut {
        let mut set = craft::keymap::Overrides::new();
        assert!(set.insert(command, vec![keys.to_string()]));
        app.shortcut_overrides = std::sync::Arc::new(set);
    }
    let ctx = app.ui_ctx().clone().unwrap();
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
