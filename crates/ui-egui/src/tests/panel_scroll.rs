//! Every panel in a dock group shorter than its contents scrolls to its last control (#10262), and a dock column
//! scrolls only when its groups do not fit it (#15059).

use std::cell::RefCell;

use craft::behavior::Axis;
use craft::behavior::dock::{Column, DockEdge, Group, Layout, Node, SplitSize, Workspace};
use egui::accesskit::Role;
use egui::{Rect, Ui, pos2, vec2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

thread_local! {
    /// The panel the harness draws.
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
}

fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
    let id = SHOWN.with(|s| s.borrow().clone());
    crate::dock::panel_body(app, ui, &id);
}

/// The panels whose last control a short dock group hides and the wheel does not bring into view.
fn unreachable_panels(room_height: f32) -> Vec<String> {
    let mut stuck = Vec::new();
    for (id, _) in crate::state::all_panels() {
        SHOWN.with(|s| *s.borrow_mut() = id.to_owned());
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        if let Err(e) = app.run("file.new", json!({"width": 200, "height": 200})) {
            panic!("file.new: {e}");
        }
        // A selected path, so the panels that edit a selection show their controls.
        if let Err(e) = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})) {
            panic!("shape.rectangle: {e}");
        }
        let mut panel = Panel::new(app, draw);
        let Some(last) = panel.lowest() else { continue };
        panel.room(vec2(300.0, room_height));
        panel.frame();
        panel.frame();
        if !panel.shows(&last) || panel.in_view(&last) {
            continue;
        }
        for _ in 0..60 {
            panel.scroll_at(pos2(150.0, room_height / 2.0), -120.0);
            if panel.in_view(&last) {
                break;
            }
        }
        if !panel.in_view(&last) {
            stuck.push(format!("{id}: {last:?}"));
        }
    }
    stuck
}

#[test]
fn every_panel_in_a_short_dock_group_scrolls_to_its_last_control() {
    let mut stuck = unreachable_panels(120.0);
    stuck.extend(unreachable_panels(60.0));
    assert!(stuck.is_empty(), "panels whose last control the wheel cannot reach: {stuck:?}");
}

/// The whole app in a window whose dock has one column: Layers, Libraries and Quick Actions, each in a group of its own.
struct ColumnWindow {
    app: VectorcraftApp,
    ctx: egui::Context,
    height: f32,
    time: f64,
    nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
}

impl ColumnWindow {
    /// A window `height` high whose groups have the heights `saved`, from the top of the column.
    fn new(height: f32, saved: [f32; 3]) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        if let Err(e) = app.run("file.new", json!({"width": 200, "height": 200})) {
            panic!("file.new: {e}");
        }
        let groups = ["layers", "libraries", crate::panels::properties::QUICK_ACTIONS_ID].into_iter().zip(saved).map(|(panel, saved)| {
            let mut group = Group::new(vec![panel.to_owned()], 0);
            group.height = Some(saved);
            group
        });
        let dock = Node::dock(DockEdge::End, vec![Column::new(groups.collect())]);
        let canvas = Node::tabs(vec![crate::panel_docking::CANVAS.to_owned()], 0);
        let root = Node::split(Axis::X, SplitSize::Ratio(0.5), canvas, dock);
        app.ui.dock_workspace = std::sync::Arc::new(Workspace::new(Layout::new(Some(root), Vec::new())));
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut window = Self { app, ctx, height, time: 0.0, nodes: Vec::new() };
        window.settle();
        window
    }

    fn screen(&self) -> Rect {
        Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, self.height))
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput { time: Some(self.time), events, screen_rect: Some(self.screen()), ..Default::default() };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        self.nodes = out.platform_output.accesskit_update.map_or_else(Vec::new, |update| update.nodes);
    }

    fn settle(&mut self) {
        for _ in 0..10 {
            self.frame(Vec::new());
        }
    }

    /// The part of the node of `role` named `label` that the last frame showed.
    fn shown(&self, role: Role, label: &str) -> Option<Rect> {
        let (_, node) = self.nodes.iter().find(|(_, node)| node.role() == role && node.label() == Some(label))?;
        let b = node.bounds()?;
        let rect = Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)).intersect(self.screen());
        rect.is_positive().then_some(rect)
    }

    /// Whether the wheel over the Layers tab, at the top of the column, moves the column's groups.
    fn wheel_moves_the_column(&mut self) -> bool {
        let before = self.shown(Role::Tab, "Layers").expect("the Layers tab shows at the top of the column");
        self.frame(vec![egui::Event::PointerMoved(before.center())]);
        for _ in 0..12 {
            self.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -200.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Unknown,
            }]);
        }
        self.settle();
        self.shown(Role::Tab, "Layers").is_none_or(|after| (after.top() - before.top()).abs() > 0.5)
    }
}

/// The height saved for a dock column's last group, from an earlier drag or a taller window, does not make the column
/// scroll: Quick Actions fills the room that Layers and Libraries leave it. In a window too short for the heights saved
/// for Layers and Libraries, the same wheel scrolls the column.
#[test]
fn a_dock_column_does_not_scroll_for_the_height_saved_for_its_last_group() {
    let saved = [200.0, 200.0, 600.0];
    let mut window = ColumnWindow::new(800.0, saved);
    let last = window.shown(Role::TabPanel, "Quick Actions").expect("the Quick Actions group shows");
    assert!(last.height() < saved[2], "the window is too short for the height saved for Quick Actions: {last:?}");
    assert!(!window.wheel_moves_the_column(), "every group fits, so the column does not scroll");

    let mut short = ColumnWindow::new(400.0, saved);
    assert!(short.wheel_moves_the_column(), "the groups above the last one keep their saved heights, so the column scrolls");
}
