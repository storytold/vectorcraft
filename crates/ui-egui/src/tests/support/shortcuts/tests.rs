/// What egui reports for the command key: Cmd on a Mac, Ctrl elsewhere. The keymap reads a
/// Mac's Ctrl as a key of its own, so Ctrl+L there is not Cmd+L.
fn cmd() -> Modifiers {
    craft::keymap::Mods::CMD.to_egui(crate::keymap::platform())
}

/// A press of `key` with `m` held.
fn press(key: Key, m: Modifiers) -> Vec<egui::Event> {
    vec![egui::Event::ModifiersChanged(m), egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: m }]
}

/// A press of logical `key` over physical `physical`, with `m` held: a layout that reports `+` while the key is `=`.
fn tap_over(key: Key, physical: Key, m: Modifiers) -> Vec<egui::Event> {
    let event = |pressed| egui::Event::Key { key, physical_key: Some(physical), pressed, repeat: false, modifiers: m };
    vec![egui::Event::ModifiersChanged(m), event(true), event(false), egui::Event::ModifiersChanged(Modifiers::NONE)]
}

/// A press and release of `key` with `m` held.
fn tap(key: Key, m: Modifiers) -> Vec<egui::Event> {
    let mut v = press(key, m);
    v.push(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: m });
    v.push(egui::Event::ModifiersChanged(Modifiers::NONE));
    v
}

/// A press of `key` that also types `text`.
fn typed(key: Key, m: Modifiers, text: &str) -> Vec<egui::Event> {
    let mut v = press(key, m);
    v.push(egui::Event::Text(text.into()));
    v
}

/// F pressed without a modifier.
fn press_f() -> Vec<egui::Event> {
    typed(Key::F, Modifiers::NONE, "f")
}

/// A context that has run its first pass, which builds the board's keymap.
fn ready(app: &mut VectorcraftApp) -> egui::Context {
    let ctx = crate::testing::ui_context();
    key_frame(app, &ctx, vec![]);
    ctx
}

/// One whole app frame delivering `events`, in a context of its own.
fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) {
    let ctx = ready(app);
    key_frame(app, &ctx, events);
}

/// Gives the current document's canvas the keyboard, as a press on it does, and runs the frame that applies it: the
/// keys a tool claims reach the canvas that has the keyboard, and these tests drive the gesture past the canvas.
fn focus_canvas(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let win = crate::doc_windows::current(app).expect("a document window");
    craft::ui::runtime::focus::request(ctx, craft::ui::runtime::focus::FocusTarget::Id(crate::canvas::canvas_id(win)));
    key_frame(app, ctx, vec![]);
}

/// `n` empty frames, `0.05` s each.
fn idle(app: &mut VectorcraftApp, ctx: &egui::Context, n: usize) {
    for _ in 0..n {
        key_frame(app, ctx, vec![]);
    }
}

/// An app with a 200 × 200 document whose window has drawn its first frame, which builds the keymap the shortcut
/// commands edit.
fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    ready(&mut app);
    app
}

fn app_with_a_selected_rectangle() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 30})).unwrap();
    ready(&mut app);
    app
}

/// The shortcut the menu item running `id` with `params` shows, as of the last frame's keymap.
fn item_shortcut(app: &VectorcraftApp, id: &str, params: Value) -> Option<String> {
    crate::menus::item_shortcut(app, id, &params).map(|c| c.to_string())
}

/// Gives `id` the chord `shortcut`, taking it from any command that holds it.
fn bind(app: &mut VectorcraftApp, id: &str, shortcut: &str) {
    app.run("shortcuts.set", json!({"id": id, "shortcut": shortcut, "force": true})).unwrap();
}

/// An app with a selected rectangle where `id` has the shortcut `shortcut` and F runs nothing else.
fn app_with_shortcut(id: &str, shortcut: &str) -> VectorcraftApp {
    let mut app = app_with_a_selected_rectangle();
    bind(&mut app, "view.screenMode", "");
    bind(&mut app, id, shortcut);
    app.ui.status.clear();
    app
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The key of the window's top dialog, else the command of what opened in its place: the framework's Find and
/// Replace dialog, which has no key, or the Smooth or Simplify slider, which the app shows over the canvas.
fn dialog_kind(app: &VectorcraftApp) -> Option<String> {
    let find = || app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<craft::text::ui::find::FindReplaceDialog>()));
    let strip = || {
        [(crate::dialogs::smooth_slider::showing(app), "object.path.smooth"), (crate::dialogs::simplify_slider::showing(app), "object.path.simplify")]
            .into_iter()
            .find_map(|(on, id)| on.then(|| id.to_string()))
    };
    match crate::tests::picks::open_dialogs(app).pop() {
        Some(d) if d.key.is_some() => d.key,
        Some(_) if find() => Some(crate::dialogs::find_replace::COMMAND.to_string()),
        Some(_) => None,
        None => strip(),
    }
}

/// The ids of the first layer's objects.
fn ids(app: &VectorcraftApp) -> Vec<u64> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect()
}

/// The text of the type object `id`, and the document's layer count.
fn text_and_layers(app: &mut VectorcraftApp, id: u64) -> (String, usize) {
    let r = app.session.execute("text.getRange", &json!({"id": id})).unwrap();
    let text = r["runs"].as_array().unwrap().iter().filter_map(|run| run["text"].as_str()).collect();
    (text, app.session.active().unwrap().doc.layers.len())
}

/// The `field` of the style of the last run of the type object `id`.
fn last_style(app: &mut VectorcraftApp, id: u64, field: &str) -> Value {
    let r = app.session.execute("text.getRange", &json!({"id": id})).unwrap();
    r["runs"].as_array().unwrap().last().unwrap()["style"][field].clone()
}

/// Starts editing the selected type object with the Type tool and selects `start..end`.
fn edit(app: &mut VectorcraftApp, start: u64, end: u64) {
    app.select_tool("type");
    app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
    app.session.set_tool_option("select", &json!({"start": start, "end": end}));
    assert!(app.session.tool_wants_text());
}

// ---- Hold bindings -------------------------------------------------------------------------

/// Frames enough to pass the hold delay.
const HOLD_FRAMES: usize = 30;

// ---- Plug-in and effect rows ---------------------------------------------------------------

/// The `(id, shortcut)` pairs `shortcuts.list` returns for `query`.
fn listed(app: &mut VectorcraftApp, query: &str) -> Vec<(String, Value)> {
    let list = app.run("shortcuts.list", json!({ "query": query })).unwrap();
    list.as_array().unwrap().iter().map(|e| (e["id"].as_str().unwrap_or_default().to_string(), e["shortcut"].clone())).collect()
}
