fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

pub(super) type Window = egui_kittest::Harness<'static, VectorcraftApp>;

/// `app` in a window that runs whole app frames, each drawn at the time [`at`] gives it, so the
/// dialog host (which lives in the window's context) shows, previews and answers as in the app.
/// Building it draws frames at times of its own, so a test opens the dialog after.
pub(super) fn window(app: VectorcraftApp) -> Window {
    let mut fonts = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 800.0)).build_ui_state(
        move |ui, app: &mut VectorcraftApp| {
            if !std::mem::replace(&mut fonts, true) {
                crate::testing::install(ui.ctx());
                return;
            }
            app.tick(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    // The window reports its place and the focus, as a host does: the approval counts its time in the focused window.
    let root = h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
    root.inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 800.0)));
    root.focused = Some(true);
    // The first frame installs the fonts; the second gives the app its context and host.
    app_step(&mut h);
    h
}

/// One frame of `h` as the hosts run the window's (`testing::part_frame`): the app gives the frame's input, and the
/// commands the pass fired run as the next frame begins.
pub(super) fn app_step(h: &mut Window) {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    app.adopt_context(&ctx);
    craft::ui::shell::embed::before_input(&ctx, |out| app.frame_input(out));
    h.step();
    crate::testing::run_fired(h.state_mut(), &ctx);
}

/// Draws a frame of `h` at `time` seconds.
pub(super) fn at(h: &mut Window, time: f64) {
    h.input_mut().time = Some(time);
    app_step(h);
}

/// Draws a frame a tenth of a second after the one before.
fn step(h: &mut Window) {
    let time = h.input_mut().time.unwrap_or(0.0) + 0.1;
    at(h, time);
}

/// The id of the dialog on top of the host.
fn top(app: &VectorcraftApp) -> Option<egui::Id> {
    app.dialogs()?.with(|host| host.open_dialogs().last().map(|d| d.id))
}

/// The values of the dialog on top of the host, as automation lists them.
fn fields(app: &VectorcraftApp) -> Value {
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().last().and_then(|d| d.fields.clone()))).unwrap_or(Value::Null)
}

/// Answers the top dialog with OK (`ok`) or Cancel and draws the frame that takes the answer.
fn answer(h: &mut Window, ok: bool) {
    let (ctx, id) = (h.ctx.clone(), top(h.state()).expect("a dialog is open"));
    let host = h.state().dialogs().expect("the dialog host");
    // A held OK (the effect dialog's) is filed for the app, which applies it and then closes the dialog.
    let done = host.with(|host| if ok { host.confirm_by_id(&ctx, id) || host.held_state(id).is_some() } else { host.cancel_by_id(&ctx, id) });
    assert!(done, "the dialog took the answer");
    step(h);
    for _ in 0..2 {
        if top(h.state()) != Some(id) {
            return;
        }
        step(h);
    }
    assert_ne!(top(h.state()), Some(id), "the answered dialog closed");
}

fn red_rect(app: &mut VectorcraftApp) -> vectorcraft_doc::NodeId {
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    vectorcraft_doc::NodeId(id)
}

fn entry<'a>(entries: &'a [menus::MenuEntry], path: &[&str], label: &str) -> Option<&'a menus::MenuEntry> {
    entries.iter().find(|e| e.path == path && e.label == label)
}

/// One control request to the app `h` draws, answered once its frames have run it.
fn control(h: &mut Window, tx: &std::sync::mpsc::Sender<craft::automation::ControlRequest>, method: &str, params: Value) -> Value {
    let ctx = h.ctx.clone();
    let (req, reply) = craft::automation::ControlRequest::new(method, params);
    tx.send(req).unwrap();
    for _ in 0..8 {
        h.state_mut().run_control(&ctx);
        step(h);
        if let Ok(r) = reply.try_recv() {
            return r;
        }
    }
    reply.try_recv().unwrap()
}

/// The label of each item of `items`, a submenu's as `name ›` followed by its items'.
fn menu_labels(items: &[menus::Node]) -> Vec<String> {
    items
        .iter()
        .flat_map(|it| match it {
            menus::Node::Item(i) => vec![i.label.clone()],
            menus::Node::Heading(label) => vec![label.clone()],
            menus::Node::Submenu { label, children, .. } => std::iter::once(format!("{label} ›")).chain(menu_labels(children)).collect(),
            _ => Vec::new(),
        })
        .collect()
}
