//! A menu bar menu opens under its title when the window sits on a second monitor that does not start at a multiple
//! of its own size (a landscape monitor beside a portrait one, their bottoms aligned).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use craft::behavior::{Monitor, MonitorKey};
use craft::ui::testing::windows::FakeSystem;
use egui::accesskit::Role;
use egui::{Event, Pos2, RawInput, Rect, pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::{VectorcraftApp, i18n};

// Integration tests link the production global shortcut mirror; each App owns it until its case ends.
static INPUT: Mutex<()> = Mutex::new(());

/// The window's content size in pixels, below a 44 px title bar on the landscape monitor.
const WINDOW_PX: [f32; 2] = [1920.0, 1156.0];
/// Where the window's content starts on the desktop, in pixels.
const WINDOW_AT_PX: [f32; 2] = [1200.0, 764.0];

/// A portrait monitor at the desktop's origin and a landscape one to its right, their bottoms aligned.
fn monitors(scale: f32) -> Vec<Monitor> {
    let portrait = Monitor::new(MonitorKey::new("portrait", [1200, 1920]), [0, 0], [1200, 1920], scale);
    let landscape = Monitor::new(MonitorKey::new("landscape", [1920, 1200]), [1200, 720], [1920, 1200], scale);
    vec![portrait, landscape]
}

struct Scene {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    scale: f32,
}

impl Scene {
    fn new(scale: f32) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let system = FakeSystem::new();
        system.set_monitors(monitors(scale));
        let spec = craft::ui::InstallSpec::new(craft::host::target::ShellInfo::default(), Arc::new(system));
        craft::ui::shell::embed::install(&ctx, spec, &vectorcraft_ui_egui::ui_fonts()).unwrap();
        Self { app, ctx, time: 0.0, scale }
    }

    /// One frame of the whole window; returns the accessibility nodes with their bounds.
    fn frame(&mut self, events: Vec<Event>) -> Vec<(Role, String, Rect)> {
        self.time += 1.0 / 30.0;
        let points = |[x, y]: [f32; 2]| pos2(x, y) / self.scale;
        let size = points(WINDOW_PX).to_vec2();
        let mut raw =
            RawInput { events, time: Some(self.time), focused: true, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
        let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.native_pixels_per_point = Some(self.scale);
        viewport.monitor_size = Some(vec2(1920.0, 1200.0) / self.scale);
        viewport.inner_rect = Some(Rect::from_min_size(points(WINDOW_AT_PX), size));
        viewport.outer_rect = Some(Rect::from_min_size(points(WINDOW_AT_PX) - vec2(0.0, 44.0 / self.scale), size + vec2(0.0, 44.0 / self.scale)));
        craft::ui::shell::embed::before_input(&self.ctx, |out| self.app.frame_input(out));
        let mut out = self.ctx.run_ui(raw, |ui| self.app.ui(ui));
        let _ = self.app.frame_input(craft::ui::runtime::frame::take_output(&self.ctx));
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.take().unwrap();
        update
            .nodes
            .into_iter()
            .filter_map(|(_, node)| {
                let b = node.bounds()?;
                let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                Some((node.role(), node.label().unwrap_or_default().to_string(), rect))
            })
            .collect()
    }
}

#[test]
fn the_file_menu_opens_under_its_title_on_a_monitor_beside_a_portrait_one() {
    let _input = INPUT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let previous = i18n::current();
    i18n::set_current(i18n::Lang::EN);
    for scale in [1.0, 1.5] {
        let mut scene = Scene::new(scale);
        for _ in 0..3 {
            scene.frame(vec![]);
        }
        let nodes = scene.frame(vec![]);
        let title = nodes.iter().find(|(role, label, _)| *role == Role::MenuItem && label == "File").map(|(_, _, rect)| *rect);
        let title = title.unwrap_or_else(|| panic!("no File title at {scale}x: {nodes:?}"));
        let at = title.center();
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        scene.frame(vec![Event::PointerMoved(at)]);
        scene.frame(vec![button(true)]);
        scene.frame(vec![button(false)]);
        let nodes = scene.frame(vec![]);
        let menu = nodes.iter().filter(|(role, _, _)| *role == Role::Menu).map(|(_, _, rect)| *rect).next();
        let menu = menu.unwrap_or_else(|| panic!("the File menu did not open at {scale}x: {nodes:?}"));
        // The menu's list sits inside the popup's frame, a few points in from the title's corner.
        assert!(
            (menu.left() - title.left()).abs() <= 8.0 && (menu.top() - title.bottom()).abs() <= 8.0,
            "at {scale}x the File menu opens at {menu:?}, not under its title at {title:?}"
        );
        // The whole menu shows: the window's content lies on the landscape monitor, so nothing cuts its room.
        let items = nodes.iter().filter(|(role, _, rect)| *role == Role::MenuItem && menu.contains_rect(*rect)).count();
        assert!(items >= 15, "at {scale}x the File menu shows {items} items in {menu:?}");
    }
    i18n::set_current(previous);
}
