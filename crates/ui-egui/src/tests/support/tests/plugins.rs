const DESATURATE: &[u8] = include_bytes!("../../../../../plugins/tests/fixtures/desaturate.wasm");
const DESATURATE_ID: &str = "org.vectorcraft.example.desaturate";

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

fn entry<'a>(entries: &'a [menus::MenuEntry], path: &[&str], label: &str) -> Option<&'a menus::MenuEntry> {
    entries.iter().find(|e| e.path == path && e.label == label)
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
