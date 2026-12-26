//! The dock area as the user sees it: whole-window frames driven by pointer and key events.

use egui::{Event, PointerButton, Pos2, Rect, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use craft::keymap::Trigger;
use craft::ui::runtime::commands;
use craft::ui::runtime::frame::{ChromeToggle, request_chrome_toggle};

use super::*;
use crate::tests_synthetic::key_frame;

mod appearance_flyout;
mod bar_popovers;
mod color_flyout;
mod font_menu;
mod layers_keys;
mod layers_locate;
mod properties_popovers;
mod slim_strip;
mod stop_popover;
mod tool_options;
mod tool_rail;
mod typing_focus;

const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1600.0, 1000.0));

struct Harness {
    app: VectorcraftApp,
    ctx: egui::Context,
    time: f64,
    nodes: Vec<(egui::accesskit::NodeId, egui::accesskit::Node)>,
    /// The node with key focus in the last frame's accessibility update.
    focus: Option<egui::accesskit::NodeId>,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The window each frame is drawn in.
    screen: Rect,
    /// Held by a window from [`settled`], whose runs a test counts.
    _steady: Option<crate::testing::SteadyInputs>,
}

impl Harness {
    /// Create a blank document and settle the initial docking layout over three frames.
    fn new() -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let mut h = Self { app, ctx, time: 0.0, nodes: Vec::new(), focus: None, shapes: Vec::new(), screen: SCREEN, _steady: None };
        h.frames(3);
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = egui::RawInput { time: Some(self.time), events, screen_rect: Some(self.screen), ..Default::default() };
        self.run(input);
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame(vec![]);
        }
    }

    /// Draw one application frame and retain its accessibility output and shapes for assertions.
    fn run(&mut self, input: egui::RawInput) {
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        let update = out.platform_output.accesskit_update;
        self.focus = update.as_ref().map(|update| update.focus);
        self.nodes = update.map_or_else(Vec::new, |update| update.nodes);
        self.shapes = out.shapes;
    }

    /// The rect of the node of `role` named like `panel` (its title, ignoring case and spaces) in the last frame.
    // PLAN: assumed the dock names a tab and an icon by the panel's title, with the roles Tab and Button.
    fn named(&self, panel: &str, role: egui::accesskit::Role) -> Option<Rect> {
        // A library panel's title is its library's name.
        let title = crate::panels::library_panel::tab_label(&self.app, panel).unwrap_or_else(|| panel.to_owned());
        let wanted = title.to_lowercase().replace(' ', "");
        self.nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label().is_some_and(|l| l.to_lowercase().replace(' ', "") == wanted))
            .find_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
    }

    /// The centre of the text field named `label` in the last frame.
    fn text_field(&self, label: &str) -> Option<Pos2> {
        self.nodes
            .iter()
            .filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput && n.label() == Some(label))
            .find_map(|(_, n)| n.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    fn tab(&self, panel: &str) -> Option<Rect> {
        self.named(panel, egui::accesskit::Role::Tab)
    }

    fn icon(&self, panel: &str) -> Option<Rect> {
        self.named(panel, egui::accesskit::Role::Button)
    }

    /// The canvas rect as the last frame drew it.
    fn canvas(&self) -> Rect {
        self.app.canvas_view().expect("the canvas was drawn").rect
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
        self.frame(vec![]);
    }

    /// Click `at` the way [`Self::click`] does, and discard the first pass of the release frame.
    /// That is the pass the Stroke link click is handled in, and the release is not replayed.
    /// The harness keeps the rerun pass's output, so a check right after reads that frame.
    fn click_in_discarded_pass(&mut self, at: Pos2) -> usize {
        let flag = egui::Id::unique("panel_docking_discard_next_pass");
        let hook = egui::Id::unique("panel_docking_discard_hook");
        if !self.ctx.data(|d| d.get_temp::<bool>(hook).unwrap_or(false)) {
            self.ctx.data_mut(|d| d.insert_temp(hook, true));
            self.ctx.on_begin_pass(
                "panel docking test discard",
                std::sync::Arc::new(move |ui: &mut egui::Ui| {
                    let ctx = ui.ctx();
                    let armed = ctx.data(|d| d.get_temp::<bool>(flag).unwrap_or(false));
                    if armed && ctx.current_pass_index() == 0 {
                        ctx.request_discard("stroke link click");
                        ctx.data_mut(|d| d.insert_temp(flag, false));
                    }
                }),
            );
        }
        self.frame(vec![Event::PointerMoved(at), button(at, true)]);
        self.ctx.data_mut(|d| d.insert_temp(flag, true));
        self.time += 0.05;
        let input = egui::RawInput { time: Some(self.time), events: vec![button(at, false)], screen_rect: Some(SCREEN), ..Default::default() };
        let out = crate::testing::app_frame(&mut self.app, &self.ctx, input);
        let passes = out.platform_output.num_completed_passes;
        let update = out.platform_output.accesskit_update;
        self.focus = update.as_ref().map(|update| update.focus);
        self.nodes = update.map_or_else(Vec::new, |update| update.nodes);
        self.shapes = out.shapes;
        passes
    }

    fn press(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.frame(vec![Event::ModifiersChanged(modifiers), Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        self.frame(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
    }

    fn f7(&mut self) {
        self.press(egui::Key::F7, egui::Modifiers::NONE);
    }

    /// Press at `from` and move to `to` in steps, holding the button.
    fn press_and_move(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from), button(from, true)]);
        for k in 1..=6 {
            let at = from + (to - from) * (k as f32 / 6.0);
            self.frame(vec![Event::PointerMoved(at)]);
        }
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.press_and_move(from, to);
        self.frame(vec![button(to, false)]);
        self.frames(2);
    }

    fn layout(&self) -> Layout<String> {
        layout_of(&self.app.ui).clone()
    }

    /// Whether the workspace remembers `panel` as hidden.
    fn hidden(&self, panel: &str) -> bool {
        self.app.ui.dock_workspace.hidden().iter().any(|(id, _)| id == panel)
    }

    /// Puts `layout` in place of the workspace's, keeping the closed and floated panels' records.
    fn set_layout(&mut self, layout: Layout<String>) {
        let ws = &self.app.ui.dock_workspace;
        let next = Workspace::from_parts(layout, ws.hidden().to_vec(), ws.floated().to_vec());
        Arc::make_mut(&mut self.app.ui.dock_workspace).replace(next);
    }

    /// Hides the panels the way Tab (`Panels`) or Shift+Tab (`PanelsKeepTools`) does.
    fn hide_panels(&mut self, toggle: ChromeToggle) {
        request_chrome_toggle(&self.ctx, ViewportId::ROOT, toggle);
        self.frames(2);
        assert!(!panels_shown(&self.app), "the panels are hidden");
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn main_panels(layout: &Layout<String>) -> Vec<String> {
    dock_columns(layout).first().map(|c| c.groups.iter().flat_map(|g| g.panels.clone()).collect()).unwrap_or_default()
}

/// The columns of the dock at the window's end edge, from the edge inwards.
fn end_columns(layout: &Layout<String>) -> &[Column<String>] {
    edge_columns(layout, DockEdge::End)
}

/// The columns of the end dock, to set a layout no command makes.
fn end_dock_mut(layout: &mut Layout<String>) -> Option<&mut Vec<Column<String>>> {
    let path = layout.dock_path(DockEdge::End)?;
    let mut node = layout.root.as_mut()?;
    for second_child in path {
        let Node::Split { first, second, .. } = node else { return None };
        node = if second_child { second } else { first };
    }
    match node {
        Node::Dock { columns, .. } => Some(columns),
        _ => None,
    }
}

/// The panels of the group holding `panel`, docked or floating.
fn group_of(layout: &Layout<String>, panel: &String) -> Vec<String> {
    layout.place(panel).and_then(|place| layout.group(&place)).map(|group| group.panels.clone()).unwrap_or_default()
}

/// Is `panel` in a column collapsed to icons?
fn in_iconic_column(layout: &Layout<String>, panel: &str) -> bool {
    layout.opens_in_flyout(&panel.to_owned())
}

/// Answers the topmost open dialog with OK or Cancel, then runs the frame's dialog pump. A held OK is answered
/// through the pump.
fn answer(app: &mut VectorcraftApp, ok: bool) {
    let ctx = app.ui_ctx.clone().expect("a frame ran");
    let id = app.dialogs().expect("a window").with(|host| host.open_dialogs().last().map(|d| d.id)).expect("a dialog is open");
    if ok {
        crate::tests::picks::answer_dialog(app, id, &[], true);
    } else {
        assert!(app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id)), "the dialog took the answer");
        crate::dialogs::host::pump(app, &ctx);
    }
    let still = app.dialogs().expect("a window").with(|host| host.open_dialogs().iter().any(|d| d.id == id));
    assert!(!still, "the dialog took the answer");
}

fn first_column_iconic(h: &Harness) -> bool {
    let layout = h.layout();
    dock_columns(&layout).first().is_some_and(|c| c.iconic)
}

#[test]
fn the_default_layout_is_the_canvas_beside_the_main_column_and_the_icon_column() {
    let mut h = Harness::new();
    let layout = h.layout();
    assert!(layout.contains(&CANVAS.to_string()), "the canvas is in the layout");
    let columns = dock_columns(&layout);
    assert_eq!(main_panels(&layout), ["properties", "layers", "libraries"]);
    let icons = columns.get(1).expect("an icon column");
    assert!(icons.iconic && !columns[0].iconic);
    assert_eq!(icons.groups.len(), ICON_PANEL_GROUPS.len());
    let properties = h.tab("properties").expect("the main column's tabs are drawn");
    let swatches = h.icon("swatches").expect("the icon column is drawn");
    assert!(swatches.right() <= properties.left(), "the icon column is inside the main column");
    assert!(h.icon("attributes").is_some_and(|rect| rect.is_positive()), "Attributes is visible in the default icon column");
    // The canvas takes the rest and gets the pointer: the Rectangle tool draws on it.
    let canvas = h.canvas();
    assert!(canvas.right() <= swatches.left() + 1.0 && canvas.width() > 800.0);
    h.app.select_tool("rectangle");
    let count = |h: &Harness| h.app.session.active().unwrap().doc.node_count();
    let before = count(&h);
    h.drag(canvas.center(), canvas.center() + vec2(60.0, 40.0));
    assert_eq!(count(&h), before + 1);
}

/// In a window too short for every icon, the icon column scrolls: the Variables icon at its foot comes into the
/// window and opens its panel.
#[test]
fn the_icon_column_scrolls_its_last_icon_into_a_short_window() {
    let mut h = Harness::new();
    h.screen = Rect::from_min_max(Pos2::ZERO, pos2(960.0, 600.0));
    h.frames(3);
    // An icon clipped away keeps an accessibility node with an empty rectangle.
    let hidden = h.icon("variables");
    assert!(hidden.is_none_or(|icon| icon.height() <= 0.0), "the Variables icon starts out of sight: {hidden:?}");
    let first = h.icon("color").expect("the icon column is drawn");
    let wheel = Event::MouseWheel {
        unit: craft::egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -200.0),
        phase: craft::egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: craft::egui::MouseWheelSource::Unknown,
    };
    h.frame(vec![Event::PointerMoved(first.center())]);
    for _ in 0..12 {
        h.frame(vec![wheel.clone()]);
    }
    h.frames(3);
    let variables = h.icon("variables").expect("the Variables icon is drawn after scrolling");
    assert!(
        variables.height() >= first.height() - 1.0 && h.screen.contains_rect(variables),
        "scrolling brings the whole Variables icon into the window: {variables:?}"
    );
    h.click(variables.center());
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("variables"), "the scrolled icon opens its panel");
}

/// The floating window holding `panel`, by its panels.
fn window_of(layout: &Layout<String>, panel: &str) -> Vec<String> {
    floating_window(layout, panel).map(window_panels).unwrap_or_default()
}

fn column_panels(layout: &Layout<String>) -> Vec<Vec<String>> {
    end_columns(layout).iter().map(|c| c.groups.iter().flat_map(|g| g.panels.clone()).collect()).collect()
}

/// Window › Layers: the menu item's command and params.
fn window_layers() -> Value {
    json!({"panel": "layers", "toggle": true})
}

fn checked(h: &Harness, params: &Value) -> Option<bool> {
    crate::menus::checked(&h.app, "window.panel", params)
}

fn group_hidden_all(h: &Harness) -> bool {
    ["properties", "layers", "libraries"].iter().all(|panel| !h.layout().contains(&panel.to_string()))
}

type Case = (&'static str, fn(&mut Harness));

/// Each panel command (and key) gives the placement it gave before the dock was the framework's: the
/// command goes in, the placement comes out of the layout.
#[test]
fn panel_commands_give_the_placement_the_old_tests_checked() {
    let cases: [Case; 21] = [
        ("reveal brings the panel to the front of its open flyout", |h| {
            h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
            h.app.run("window.panel", json!({"panel": "properties"})).unwrap();
            h.frames(1);
            apply(&mut h.app, Some(&h.ctx), vec![Action::activate("layers".into())]).unwrap();
            h.frames(1);
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"), "the flyout is still named for its opening icon");
            assert_eq!(flyout_tab(&h.layout(), "properties").as_deref(), Some("layers"), "Layers is in front");
            reveal_panel(&mut h.app, "properties").unwrap();
            h.frames(1);
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"), "the flyout stays open");
            assert_eq!(flyout_tab(&h.layout(), "properties").as_deref(), Some("properties"), "Properties is in front");
            reveal_panel(&mut h.app, "properties").unwrap();
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"), "revealed while in front, it stays");
        }),
        ("a character field shortcut raises the floating character panel", |h| {
            let id = h.app.run("text.create", json!({"x": 20, "y": 50, "text": "AVAX"})).unwrap()["id"].clone();
            h.app.run("select.set", json!({"ids": [id]})).unwrap();
            h.app.run("window.panel.float", json!({"panel": "character"})).unwrap();
            h.frames(1);
            assert!(showing(&h.app.ui, "character"));
            assert_eq!(h.app.dock_rt.raise, None);
            for command in ["type.highlightKerning", "type.highlightTracking", "type.highlightFontName", "type.highlightFontSize"] {
                h.app.run(command, json!({})).unwrap();
                assert_eq!(h.app.dock_rt.raise.as_deref(), Some("character"), "{command}");
                h.frames(1);
                assert!(showing(&h.app.ui, "character"), "{command} leaves the panel showing");
            }
        }),
        ("a character field shortcut ends the hide of the panels", |h| {
            let id = h.app.run("text.create", json!({"x": 20, "y": 50, "text": "AVAX"})).unwrap()["id"].clone();
            h.app.run("select.set", json!({"ids": [id]})).unwrap();
            h.app.run("window.panel.float", json!({"panel": "character"})).unwrap();
            h.frames(1);
            let rect = floating_window(&h.layout(), "character").map(|w| w.rect);
            h.hide_panels(ChromeToggle::Panels);
            h.app.run("type.highlightKerning", json!({})).unwrap();
            h.frames(2);
            assert!(panels_shown(&h.app) && visible(&h.app, "character"), "the panel shows");
            assert_eq!(floating_window(&h.layout(), "character").map(|w| w.rect), rect, "where it was");
            // In Presentation Mode the shortcut still focuses the field, and the panel shows when the mode ends.
            h.app.ui.screen_mode = 3;
            assert_eq!(h.app.run("type.highlightTracking", json!({})).unwrap(), json!({"field": "tracking"}));
            h.app.ui.screen_mode = 0;
            assert!(visible(&h.app, "character"), "the panel stays in place");
        }),
        ("the dock collapses to icons and back", |h| {
            assert!(!first_column_iconic(h));
            h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
            h.frames(1);
            assert!(first_column_iconic(h) && h.icon("properties").is_some());
            h.app.run("window.collapseDock", json!({"collapsed": false})).unwrap();
            h.frames(1);
            assert!(!first_column_iconic(h) && h.tab("properties").is_some());
        }),
        ("float onto, above and below stack with a floating group", |h| {
            h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
            h.app.run("window.panel.float", json!({"panel": "stroke", "onto": "Swatches"})).unwrap();
            assert_eq!(group_of(&h.layout(), &"stroke".into()), vec!["swatches".to_string(), "stroke".into()], "a tab of its group");
            h.app.run("window.panel.float", json!({"panel": "color", "below": "swatches"})).unwrap();
            h.app.run("window.panel.float", json!({"panel": "gradient", "above": "swatches"})).unwrap();
            let layout = h.layout();
            let window = window_of(&layout, "swatches");
            for panel in ["color", "gradient", "stroke"] {
                assert!(window.contains(&panel.to_string()), "{panel} in the window: {window:?}");
            }
            assert_eq!(group_of(&layout, &"color".into()), vec!["color".to_string()], "a group of its own below");
            assert_eq!(group_of(&layout, &"gradient".into()), vec!["gradient".to_string()]);
            h.frames(1);
            // The window floats at the theme's float size, where the strip of Swatches' group shows its front tab,
            // Stroke, and lists Swatches in its overflow.
            let (top, middle, bottom) = (h.tab("gradient").unwrap(), h.tab("stroke").unwrap(), h.tab("color").unwrap());
            assert!(top.top() < middle.top() && middle.top() < bottom.top(), "gradient above, color below");
            // `onto` names a floating group; a docked one is refused.
            assert!(h.app.run("window.panel.float", json!({"panel": "stroke", "onto": "layers"})).is_err());
        }),
        ("float collapsed minimizes its window", |h| {
            h.app.run("window.panel.float", json!({"panel": "swatches", "collapsed": true})).unwrap();
            assert!(floating_window(&h.layout(), "swatches").is_some() && group_minimized(&h.layout(), "swatches"));
            h.app.run("window.panel.float", json!({"panel": "swatches", "collapsed": false})).unwrap();
            assert!(floating_window(&h.layout(), "swatches").is_some() && !group_minimized(&h.layout(), "swatches"));
            let r = h.app.run("window.panel.collapse", json!({"panel": "Layers"})).unwrap();
            assert_eq!((r["panel"].clone(), r["collapsed"].clone()), (json!("layers"), json!(true)), "a docked group minimizes too");
        }),
        ("dock column n docks a column at that place", |h| {
            let before = end_columns(&h.layout()).len();
            h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
            h.app.run("window.panel.float", json!({"panel": "color", "below": "swatches"})).unwrap();
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
            let layout = h.layout();
            let columns = end_columns(&layout);
            assert_eq!(columns.len(), before + 1);
            let panels: Vec<&String> = columns[2].groups.iter().flat_map(|g| &g.panels).collect();
            assert_eq!(panels, ["swatches", "color"], "the whole floating window, next to the icon column");
            assert!(layout.floating.is_empty());
            // `true` docks at the innermost place; without `group`, the panel leaves its group.
            h.app.run("window.panel.dock", json!({"panel": "layers", "column": true})).unwrap();
            let layout = h.layout();
            let columns = end_columns(&layout);
            assert_eq!(columns.len(), before + 2);
            assert_eq!(columns.last().unwrap().groups[0].panels, vec!["layers".to_string()]);
            assert_eq!(main_panels(&layout), ["properties", "libraries"]);
        }),
        ("dock icon puts a panel in the icon column", |h| {
            h.app.run("window.panel.dock", json!({"panel": "layers", "icon": true})).unwrap();
            let layout = h.layout();
            assert!(in_iconic_column(&layout, "layers"));
            assert!(!main_panels(&layout).contains(&"layers".to_string()));
            assert_eq!(group_of(&layout, &"layers".into()), vec!["layers".to_string()], "a row of its own");
        }),
        ("a docked column moves to a later place and back", |h| {
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
            h.app.run("window.panel.dock", json!({"panel": "color", "column": 2})).unwrap();
            assert_eq!(column_panels(&h.layout())[2..], [vec!["swatches".to_string()], vec!["color".to_string()]]);
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 2})).unwrap();
            assert_eq!(column_panels(&h.layout())[2..], [vec!["color".to_string()], vec!["swatches".to_string()]], "swatches moved inwards");
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
            assert_eq!(column_panels(&h.layout())[2..], [vec!["swatches".to_string()], vec!["color".to_string()]], "and back");
            let before = h.layout();
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
            assert_eq!(h.layout(), before, "already there");
        }),
        ("column places and icon count from the icon column", |h| {
            // A layout converted from an old dock split side by side, with the dock collapsed: two
            // collapsed tree columns before the icon column. No command makes it, so it is set directly.
            let mut layout = h.layout();
            {
                let columns = end_dock_mut(&mut layout).expect("the layout has an end dock");
                let libraries = columns[0].groups[0].panels.pop().unwrap();
                assert_eq!(libraries, "libraries");
                columns.insert(1, Column::new(vec![Group::new(vec![libraries], 0)]).with_iconic(true));
                columns[0].iconic = true;
            }
            assert!(layout.validate().is_ok());
            h.set_layout(layout);
            h.app.run("window.panel.dock", json!({"panel": "layers", "icon": true})).unwrap();
            let columns = column_panels(&h.layout());
            assert!(columns[2].contains(&"layers".to_string()), "{columns:?}");
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
            let columns = column_panels(&h.layout());
            assert_eq!(columns[..2], [vec!["properties".to_string()], vec!["libraries".to_string()]]);
            assert_eq!(columns[3], ["swatches"], "next to the icon column: {columns:?}");

            // No icon column: `icon` makes one.
            let mut layout = h.layout();
            {
                let columns = end_dock_mut(&mut layout).expect("the layout has an end dock");
                columns.remove(2);
            }
            h.set_layout(layout);
            assert_eq!(icon_column(end_columns(&h.layout())), None);
            h.app.run("window.panel.dock", json!({"panel": "properties", "icon": true})).unwrap();
            let layout = h.layout();
            assert!(in_iconic_column(&layout, "properties"));
            assert!(icon_column(end_columns(&layout)).is_none_or(|k| column_panels(&layout)[k].contains(&"properties".to_string())));
        }),
        ("F7 hides and restores the expanded Layers tab", |h| {
            h.f7();
            assert!(showing(&h.app.ui, "layers"), "the first press activates the tab");
            h.f7();
            assert!(!showing(&h.app.ui, "layers"), "a second press hides the active tab");
            assert!(h.hidden("layers"));
            h.f7();
            assert!(showing(&h.app.ui, "layers"), "the next press restores it");
            assert_eq!(main_panels(&h.layout()), ["properties", "layers", "libraries"]);

            h.app.run("window.panel.collapse", json!({"panel": "layers", "collapsed": true})).unwrap();
            let group_minimized = |h: &Harness| {
                let layout = h.layout();
                dock_columns(&layout).iter().flat_map(|c| &c.groups).find(|g| g.panels.contains(&"layers".to_string())).unwrap().minimized
            };
            assert!(group_minimized(h));
            h.f7();
            assert!(!group_minimized(h), "the first press expands a collapsed group");
            h.f7();
            assert!(!showing(&h.app.ui, "layers"), "the following press hides the expanded group");
        }),
        ("F7 activates a background tab before hiding it", |h| {
            h.app.run("window.panel.move", json!({"panel": "layers", "anchor": "properties"})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
            let before = group_of(&h.layout(), &"layers".into());
            assert!(!showing(&h.app.ui, "layers"));
            h.f7();
            assert!(showing(&h.app.ui, "layers"));
            h.f7();
            assert!(group_hidden_all(h));
            h.f7();
            assert!(showing(&h.app.ui, "layers"));
            assert_eq!(group_of(&h.layout(), &"layers".into()), before);
        }),
        ("F7 hides and restores the whole expanded group", |h| {
            h.f7();
            h.f7();
            assert!(group_hidden_all(h));
            h.f7();
            assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers", "libraries"]);
            assert!(showing(&h.app.ui, "layers"));
            h.f7();
            h.app.run("window.panel", json!({"panel": "properties", "toggle": true})).unwrap();
            assert_eq!(group_of(&h.layout(), &"properties".into()), ["properties", "layers", "libraries"]);
            assert!(showing(&h.app.ui, "properties"));
        }),
        ("a tool's panel request shows the panel and a second keeps it shown", |h| {
            // A tool's request for the Transform panel (a double-click on a shape's corner widget) shows and
            // selects it wherever it is: closed, floating, behind another tab, in an icon column or in a hidden dock.
            let ask_twice = |h: &mut Harness, case: &str| {
                for n in 1..=2 {
                    crate::canvas::apply_requests(&mut h.app, Ok(vec![vectorcraft_engine::UiRequest::Panel("transform".into())]));
                    h.frames(2);
                    assert!(visible(&h.app, "transform"), "{case}: request {n}");
                }
            };
            if h.layout().contains(&"transform".to_string()) {
                h.app.run("window.panel.close", json!({"panel": "transform"})).unwrap();
            }
            assert!(!visible(&h.app, "transform"));
            ask_twice(h, "closed");
            h.app.run("window.panel.float", json!({"panel": "transform"})).unwrap();
            h.frames(1);
            ask_twice(h, "floating");
            h.app.run("window.panel.move", json!({"panel": "transform", "anchor": "properties"})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
            h.frames(1);
            assert!(!visible(&h.app, "transform"));
            ask_twice(h, "behind another tab");
            h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
            h.frames(1);
            assert!(in_iconic_column(&h.layout(), "transform"));
            ask_twice(h, "in an icon column");
            h.hide_panels(ChromeToggle::Panels);
            ask_twice(h, "in a hidden dock");
            assert!(panels_shown(&h.app), "the request ends the hide");
        }),
        ("F7 hides and restores a floating tab group", |h| {
            h.app.run("window.panel.float", json!({"panel": "layers", "group": true})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
            h.frames(1);
            let before = h.layout();
            let rect = floating_window(&before, "layers").unwrap().rect;
            assert_eq!(group_of(&before, &"layers".into()), ["properties", "layers", "libraries"]);
            h.f7();
            assert!(floating_window(&h.layout(), "layers").is_none());
            assert!(group_hidden_all(h));
            h.f7();
            assert_eq!(floating_window(&h.layout(), "layers").unwrap().rect, rect);
            assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers", "libraries"]);
            assert!(showing(&h.app.ui, "layers"));
        }),
        ("F7 toggles a multi-tab icon flyout", |h| {
            h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
            h.frames(1);
            assert!(in_iconic_column(&h.layout(), "layers"));
            assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers", "libraries"]);
            h.f7();
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"));
            h.f7();
            assert_eq!(h.app.ui.open_panel, None);
            assert!(in_iconic_column(&h.layout(), "layers"));
            assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers", "libraries"]);
        }),
        ("panel function keys toggle icon flyouts and floating groups", |h| {
            h.press(egui::Key::F5, egui::Modifiers::NONE);
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("brushes"));
            h.press(egui::Key::F5, egui::Modifiers::NONE);
            assert_eq!(h.app.ui.open_panel, None);
            h.press(egui::Key::F5, egui::Modifiers::NONE);
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("brushes"));

            h.app.run("window.panel.float", json!({"panel": "layers"})).unwrap();
            h.frames(1);
            let rect = floating_window(&h.layout(), "layers").unwrap().rect;
            h.f7();
            assert!(floating_window(&h.layout(), "layers").is_none());
            h.f7();
            assert_eq!(floating_window(&h.layout(), "layers").unwrap().rect, rect);
            h.app.run("window.panel.dock", json!({"panel": "layers"})).unwrap();
            h.f7();
            assert!(!showing(&h.app.ui, "layers"), "the expanded dock also toggles");
        }),
        ("Window > Layers from a Tab-hidden dock reveals the named front tab", |h| {
            // Choosing it shows the dock with Layers where it was instead of closing the tab.
            let item = window_layers();
            h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
            assert_eq!(checked(h, &item), Some(true));
            let before = h.layout();
            h.hide_panels(ChromeToggle::Panels);
            assert_eq!(checked(h, &item), Some(false), "no check mark while Tab hides the panels");
            h.app.run("window.panel", item.clone()).unwrap();
            h.frames(2);
            assert!(panels_shown(&h.app) && visible(&h.app, "layers"), "Layers shows");
            assert_eq!(h.layout(), before, "in its place");
            assert_eq!(checked(h, &item), Some(true));
            h.app.run("window.panel", item.clone()).unwrap();
            assert!(!h.layout().contains(&"layers".to_string()), "a visible panel closes");
            assert!(h.layout().contains(&"properties".to_string()), "only the panel named");
            assert_eq!(checked(h, &item), Some(false));
        }),
        ("Window > Layers from a Shift+Tab-hidden floating window reveals it", |h| {
            let item = window_layers();
            h.app.run("window.panel.float", json!({"panel": "layers"})).unwrap();
            h.frames(1);
            let rect = floating_window(&h.layout(), "layers").map(|w| w.rect);
            assert!(rect.is_some());
            for params in [item.clone(), json!({"panel": "layers"})] {
                h.hide_panels(ChromeToggle::PanelsKeepTools);
                assert_eq!(checked(h, &item), Some(false), "{params}: no check mark while Shift+Tab hides the panels");
                h.app.run("window.panel", params.clone()).unwrap();
                h.frames(2);
                assert!(panels_shown(&h.app) && visible(&h.app, "layers"), "{params}: Layers shows");
                assert_eq!(floating_window(&h.layout(), "layers").map(|w| w.rect), rect, "{params}: where it was");
            }
        }),
        ("Window > Layers with a hidden iconic or closed panel", |h| {
            let item = window_layers();
            h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
            h.app.run("window.panel", item.clone()).unwrap();
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"));
            assert_eq!(checked(h, &item), Some(true));
            h.hide_panels(ChromeToggle::Panels);
            assert_eq!(checked(h, &item), Some(false), "no check mark with the dock hidden");
            h.app.run("window.panel", item.clone()).unwrap();
            h.frames(2);
            assert!(panels_shown(&h.app), "the dock shows");
            assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "the flyout stays open");
            assert_eq!(checked(h, &item), Some(true));
            h.app.run("window.panel", item.clone()).unwrap();
            assert_eq!(h.app.ui.open_panel, None, "a visible flyout puts away");

            *h = Harness::new();
            let libraries = json!({"panel": "libraries", "toggle": true});
            h.app.run("window.panel.close", json!({"panel": "libraries"})).unwrap();
            h.app.run("window.panel.activate", json!({"panel": "properties"})).unwrap();
            h.hide_panels(ChromeToggle::Panels);
            assert_eq!((checked(h, &libraries), checked(h, &item)), (Some(false), Some(false)));
            h.app.run("window.panel", libraries.clone()).unwrap();
            h.frames(2);
            assert!(panels_shown(&h.app) && visible(&h.app, "libraries"), "a closed panel comes back");
            h.app.run("window.panel", item.clone()).unwrap();
            assert!(visible(&h.app, "layers") && !visible(&h.app, "properties"), "a background tab comes to the front");
            assert_eq!((checked(h, &libraries), checked(h, &item)), (Some(false), Some(true)), "the tab in front is checked");
        }),
        ("F7 from a Tab-hidden dock reveals the named group", |h| {
            h.f7();
            assert!(visible(&h.app, "layers"));
            let before = h.layout();
            h.hide_panels(ChromeToggle::Panels);
            h.f7();
            h.frames(2);
            assert!(panels_shown(&h.app) && visible(&h.app, "layers"), "F7 shows the hidden group");
            assert_eq!(h.layout(), before);
            h.f7();
            assert!(group_hidden_all(h), "the next press hides the group");
        }),
    ];
    for (name, case) in cases {
        eprintln!("case: {name}");
        case(&mut Harness::new());
    }
}

#[test]
fn window_panels_peek_rejects_what_it_cannot_show_and_changes_nothing() {
    let mut h = Harness::new();
    assert_eq!(h.app.run("window.panels.peek", json!({"side": "right"})).unwrap_err(), "the panels are not hidden");
    h.hide_panels(ChromeToggle::Panels);
    for side in [json!("up"), json!(1), json!(true), json!("Right")] {
        assert_eq!(h.app.run("window.panels.peek", json!({"side": side})).unwrap_err(), "`side` must be left, right or null", "{side}");
    }
    assert_eq!(h.app.run("window.panels.peek", json!({"side": "left"})).unwrap_err(), "no panels are docked on the left side");
    assert_eq!(h.app.run("window.panels.peek", json!({})).unwrap(), Value::Null, "nothing to hide");
    h.frames(2);
    assert!(h.tab("properties").is_none() && !panels_shown(&h.app), "the refusals changed nothing");
    assert_eq!(h.app.run("window.panels.peek", json!({"side": "right"})).unwrap(), json!("right"));
    assert_eq!(h.app.run("window.panels.peek", json!({"side": null})).unwrap(), Value::Null);
    h.app.ui.screen_mode = 3;
    assert_eq!(h.app.run("window.panels.peek", json!({"side": "right"})).unwrap_err(), "panels can't be shown in Presentation Mode");
    h.app.ui.screen_mode = 0;
}

/// In full screen Shift+Tab shows the docked panels on both sides of the canvas and leaves the Tools panel hidden, with
/// its place kept. The Tools panel shows while its window edge is revealed, and Tab shows everything.
#[test]
fn shift_tab_in_full_screen_shows_the_panels_without_the_tools_panel() {
    const TOOLS: &str = crate::toolbar::TOOLS;
    let mut h = Harness::new();
    h.app.run("window.panel.dock", json!({"panel": "layers", "side": "Start"})).unwrap();
    h.app.run("view.screenMode", json!({"mode": 2})).unwrap();
    h.frames(3);
    let layout = h.layout();
    let canvas = h.canvas();
    let shown = |h: &Harness| ["layers", "properties", TOOLS].map(|panel| (column_rect(&h.app, panel).is_some(), panel_body_shown(&h.app, panel)));
    let toggle = |h: &mut Harness, toggle: ChromeToggle| {
        request_chrome_toggle(&h.ctx, ViewportId::ROOT, toggle);
        h.frames(3);
    };
    assert_eq!(shown(&h), [(false, false); 3], "full screen shows the canvas alone");

    toggle(&mut h, ChromeToggle::PanelsKeepTools);
    assert_eq!(shown(&h), [(true, true), (true, true), (false, false)], "the panels show and the Tools panel does not");
    assert_eq!(h.canvas(), canvas, "the panels lie over the canvas");
    assert_eq!(h.layout(), layout, "the Tools panel keeps its place");
    toggle(&mut h, ChromeToggle::Reveal(Some(craft::ui::runtime::env::RevealEdge::Start)));
    assert_eq!(shown(&h), [(true, true); 3], "the revealed edge shows its Tools panel too");
    toggle(&mut h, ChromeToggle::Reveal(None));
    assert_eq!(shown(&h), [(true, true), (true, true), (false, false)], "the Tools panel hides again");
    toggle(&mut h, ChromeToggle::PanelsKeepTools);
    assert_eq!(shown(&h), [(false, false); 3], "the second Shift+Tab hides the panels");

    toggle(&mut h, ChromeToggle::Panels);
    assert_eq!(shown(&h), [(true, true); 3], "Tab shows the Tools panel with the others");
}

/// In full screen, showing the bars leaves the panels as they are while the bars already show: the ones Shift+Tab hid
/// beside them stay hidden.
#[test]
fn showing_the_bars_in_full_screen_keeps_the_panels_shift_tab_hid() {
    let mut h = Harness::new();
    h.app.run("view.screenMode", json!({"mode": 2})).unwrap();
    h.frames(3);
    let bars = |h: &Harness| h.app.dock_rt.shell.as_ref().is_some_and(tab_reveals);
    assert!(!bars(&h), "full screen hides the bars");
    show_bars(&mut h.app);
    h.frames(3);
    assert!(bars(&h));
    assert!(panel_body_shown(&h.app, "properties"), "the panels show with the bars");

    request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
    h.frames(3);
    assert!(bars(&h) && !panel_body_shown(&h.app, "properties"), "Shift+Tab hides the panels and leaves the bars");
    show_bars(&mut h.app);
    h.frames(3);
    assert!(bars(&h) && !panel_body_shown(&h.app, "properties"), "nothing changes while the bars show");
}

#[test]
fn edge_panels_are_the_docked_panels_on_each_side_of_the_canvas() {
    let layout = default_workspace(&[]).layout().clone();
    let right = peek::edge_panels(&layout, peek::Edge::Right);
    assert!(right.contains(&"properties".to_string()) && right.contains(&"swatches".to_string()));
    assert!(!right.contains(&CANVAS.to_string()));
    assert!(peek::edge_panels(&layout, peek::Edge::Left).is_empty());
    let mirrored = Layout::new(
        Some(Node::split(Axis::X, SplitSize::FixedFirst(310.0), Node::tabs(vec!["layers".to_string()], 0), Node::tabs(vec![CANVAS.to_string()], 0))),
        Vec::new(),
    );
    assert_eq!(peek::edge_panels(&mirrored, peek::Edge::Left), ["layers"]);
    assert!(peek::edge_panels(&mirrored, peek::Edge::Right).is_empty());
}

#[test]
fn a_library_panel_opens_renames_and_closes() {
    let mut h = Harness::new();
    h.app.run("window.swatchLibrary", json!({"library": "pastels"})).unwrap();
    let pastels = "library:swatches:pastels".to_string();
    h.frame(vec![]);
    assert!(floating_window(&h.layout(), &pastels).is_some(), "a library panel floats");
    assert!(h.tab(&pastels).is_some());
    h.app.run("ui.libraryPanel", json!({"panel": pastels, "library": "web-safe-216"})).unwrap();
    let web = "library:swatches:web-safe-216".to_string();
    h.frame(vec![]);
    assert!(h.layout().contains(&web) && !h.layout().contains(&pastels));
    assert!(h.tab(&web).is_some());
    h.app.run("window.panel.close", json!({"panel": web})).unwrap();
    h.frame(vec![]);
    assert!(!h.layout().contains(&web));
}

#[test]
fn invalid_docking_parameters_change_nothing() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    let before = h.layout();
    for (id, params) in [
        ("window.panel.float", json!({"panel": "layers", "onto": "nope"})),
        ("window.panel.float", json!({"panel": "layers", "onto": "swatches", "below": "swatches"})),
        ("window.panel.float", json!({"panel": "layers", "onto": "swatches", "x": 10, "y": 10})),
        ("window.panel.float", json!({"panel": "swatches", "onto": "swatches"})),
        ("window.panel.float", json!({"panel": "layers", "icon": true})),
        ("window.panel.float", json!({"panel": "layers", "collapsed": "yes"})),
        ("window.panel.dock", json!({"panel": "layers", "icon": true, "anchor": "swatches"})),
        ("window.panel.dock", json!({"panel": "layers", "column": 0})),
        ("window.panel.dock", json!({"panel": "layers", "column": "left"})),
        ("window.panel.dock", json!({"panel": "layers", "icon": "yes"})),
    ] {
        assert!(h.app.run(id, params.clone()).is_err(), "{id} {params}");
        assert_eq!(h.layout(), before, "{id} {params} changed the layout");
    }
}

#[test]
fn ui_docking_reports_the_layout_and_the_dock_state() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    h.frame(vec![]);
    let tab = h.tab("layers").unwrap();
    h.click(tab.center());
    // A press on a tab leaves the keys where they were (the dock's TabStrip::keeps_focus); a click in the panel's
    // search field gives the panel the keys.
    h.click(h.text_field("Search layers").expect("the Layers panel's search field"));
    let report = inspect(&h.app, &h.ctx);
    assert_eq!(report["layout"], serde_json::to_value(h.layout()).unwrap());
    assert_eq!(report["focused"], json!("layers"));
    for key in ["flyout", "hidden", "columns", "windows", "peek", "panelsShown"] {
        assert!(report.get(key).is_some(), "{key} in the report");
    }
    assert!(report.get("hitRects").is_none() && report.get("customized").is_none(), "the dock-only hit list is gone");
    assert!(report["columns"].as_array().is_some_and(|columns| !columns.is_empty()), "the columns follow the layout");
    assert_eq!(report["panelsShown"], json!(panels_shown(&h.app)));
}

#[test]
fn window_menu_panels_without_a_place_open_in_their_icon_group_or_float() {
    let mut h = Harness::new();
    // A saved layout that lost Swatches without remembering where it was.
    let mut layout = h.layout();
    layout.apply(Action::close("swatches".into())).unwrap();
    h.set_layout(layout);
    Arc::make_mut(&mut h.app.ui.dock_workspace).forget_hidden(|_| true);
    h.app.run("window.panel", json!({"panel": "Swatches"})).unwrap();
    let layout = h.layout();
    assert!(in_iconic_column(&layout, "swatches"), "back in the icon column");
    let group = dock_columns(&layout).iter().flat_map(|c| &c.groups).find(|g| g.panels.contains(&"swatches".to_string())).unwrap().panels.clone();
    assert!(group.contains(&"brushes".to_string()), "with its icon group: {group:?}");
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("swatches"), "its flyout opens");
    // A panel of no icon group floats.
    h.app.run("window.panel", json!({"panel": "openType"})).unwrap();
    assert!(floating_window(&h.layout(), "openType").is_some());
    h.frame(vec![]);
    assert!(h.tab("openType").is_some());
}

/// A tool rail with no place to go back to docks in a column of its own at the start edge, one step wide: a strip that
/// was never open, one closed beside a toolbar that is gone since, whichever way it is shown again, one that floats and
/// was never docked, and one in a window with no other docked panel.
#[test]
fn a_tool_rail_without_a_place_docks_in_a_column_of_its_own() {
    let mut h = Harness::new();
    let strip = crate::toolbar::strip_id(&crate::toolbar::Owner::Tools, "rectangle");
    let alone = |h: &Harness| {
        let layout = h.layout();
        let (slot, column) = column_of(&layout, &strip).expect("the strip is open");
        assert_eq!(column.panels().collect::<Vec<_>>(), [&strip]);
        assert_eq!((slot.map(|(edge, _)| edge), column.steps), (Some(DockEdge::Start), Some(1)));
    };
    h.app.run("window.panel.dock", json!({"panel": strip})).unwrap();
    alone(&h);
    for dock in [true, false] {
        h.app.run("window.panel.close", json!({"panel": strip})).unwrap();
        let ws = &h.app.ui.dock_workspace;
        let mut hidden = ws.hidden().to_vec();
        let (_, place) = hidden.iter_mut().find(|(panel, _)| *panel == strip).expect("the strip's place is recorded");
        place.anchor = Some("toolbar:99".into());
        let next = Workspace::from_parts(ws.layout().clone(), hidden, ws.floated().to_vec());
        Arc::make_mut(&mut h.app.ui.dock_workspace).replace(next);
        if dock {
            h.app.run("window.panel.dock", json!({"panel": strip})).unwrap();
        } else {
            reveal_panel(&mut h.app, &strip).unwrap();
        }
        alone(&h);
    }
    for group in [false, true] {
        let mut h = Harness::new();
        h.app.run("window.floatTools", json!({"tool": "rectangle", "floating": true})).unwrap();
        assert!(floating_window(&h.layout(), &strip).is_some());
        h.app.run("window.panel.dock", json!({"panel": strip, "group": group})).unwrap();
        alone(&h);
    }
    let mut h = Harness::new();
    let layout = h.layout();
    for panel in layout.panels().into_iter().filter(|panel| *panel != CANVAS) {
        h.app.run("window.panel.close", json!({"panel": panel})).unwrap();
    }
    assert_eq!(h.layout().panels(), [CANVAS]);
    h.app.run("window.panel.dock", json!({"panel": strip})).unwrap();
    alone(&h);
}

/// The rect and the clip rect of the first text painted in the last frame that `matches`.
fn painted_text(h: &Harness, matches: impl Fn(&str) -> bool) -> Option<(Rect, Rect)> {
    crate::tests_labels::painted_shapes(&h.shapes).into_iter().find_map(|(shape, transform, clip)| match shape {
        egui::Shape::Text(t) if matches(t.galley.text()) => Some((transform * t.galley.rect.translate(t.pos.to_vec2()), clip)),
        _ => None,
    })
}

/// Where `label` is painted as the caption of a field in the last frame, with the clip it is painted in: the text a colon
/// follows. The colon is a text of its own.
fn painted_caption(h: &Harness, label: &str) -> Option<(Rect, Rect)> {
    let texts: Vec<_> = crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter_map(|(shape, transform, clip)| match shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), transform * t.galley.rect.translate(t.pos.to_vec2()), clip)),
            _ => None,
        })
        .collect();
    let colon_after = |caption: &Rect| {
        texts
            .iter()
            .any(|(text, colon, _)| text == ":" && caption.y_range().contains(colon.center().y) && (colon.left() - caption.right()).abs() < 1.0)
    };
    texts.iter().find(|(text, rect, _)| text == label && colon_after(rect)).map(|(_, rect, clip)| (*rect, *clip))
}

/// The Tabs, Paragraph and Links flyouts are tall enough for their empty states. In German, whose messages
/// wrap onto more lines than the English ones, at the default flyout width and at a narrow one, every line of the
/// message shows inside the flyout, and the Links message ends above the Link Information section.
#[test]
fn an_empty_state_flyout_shows_its_whole_message() {
    for width in [None, Some(259.0)] {
        for (panel, needle) in [("tabs", "Tabstopps"), ("paragraph", "Absatzattribute"), ("links", "Platzieren")] {
            let mut h = Harness::new();
            h.app.session.prefs.interface_language = "de".into();
            let mut layout = h.layout();
            for p in ["tabs", "links"] {
                let _ = layout.apply(Action::close(p.into()));
            }
            let columns = end_dock_mut(&mut layout).expect("the end dock");
            let column = columns.iter_mut().find(|c| c.iconic).expect("the icon column");
            for p in ["tabs", "links"] {
                column.groups.push(Group::new(vec![p.to_string()], 0));
            }
            for group in &mut column.groups {
                group.flyout_width = width;
            }
            h.set_layout(layout);
            h.frames(3);
            h.app.ui.open_panel = Some(panel.to_string());
            h.frames(8);
            let (message, clip) = painted_text(&h, |text| text.contains(needle)).unwrap_or_else(|| panic!("{panel}: the message is painted"));
            assert!(message.bottom() <= clip.bottom() + 0.5, "{panel} at {width:?}: the message {message:?} is cut off at {clip:?}");
            if panel == "links" {
                let (info, _) = painted_text(&h, |text| text == "Verknüpfungsinformationen").expect("the Link Information heading is painted");
                assert!(message.bottom() <= info.top(), "links at {width:?}: the message {message:?} runs into the heading {info:?}");
            }
        }
    }
}

/// The tab in front of the docked group that holds `panel`.
fn front_of_group(layout: &Layout<String>, panel: &str) -> Option<String> {
    dock_columns(layout).into_iter().flat_map(|c| &c.groups).find(|g| g.panels.iter().any(|p| p == panel)).and_then(|g| g.active_panel()).cloned()
}

#[test]
fn a_panel_that_opens_floating_leaves_the_docked_tabs_as_they_were() {
    let mut h = Harness::new();
    assert_eq!(front_of_group(&h.layout(), "properties").as_deref(), Some("properties"));
    for panel in ["openType", "docInfo", "imageTrace"] {
        h.app.run("window.panel", json!({"panel": panel})).unwrap();
        h.frame(vec![]);
        let layout = h.layout();
        assert!(floating_window(&layout, panel).is_some(), "{panel} floats");
        assert_eq!(main_panels(&layout), ["properties", "layers", "libraries"], "after {panel}");
        assert_eq!(front_of_group(&layout, "properties").as_deref(), Some("properties"), "Properties stays in front after {panel}");
    }
    // A panel placed in a window of its own at a point leaves them as well.
    place_floating(&mut h.app, "magicWand", pos2(200.0, 200.0), 0.0).unwrap();
    let layout = h.layout();
    assert!(floating_window(&layout, "magicWand").is_some());
    assert_eq!(front_of_group(&layout, "properties").as_deref(), Some("properties"), "Properties stays in front after a placed panel");
}

#[test]
fn f7_restores_only_tabs_hidden_with_the_group() {
    let mut h = Harness::new();
    h.app.run("window.panel.close", json!({"panel": "libraries"})).unwrap();
    assert!(h.hidden("libraries"));
    h.f7();
    h.f7();
    assert!(["properties", "layers"].iter().all(|panel| h.hidden(panel)));
    h.f7();
    assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers"]);
    assert!(!h.layout().contains(&"libraries".to_string()));
    assert!(showing(&h.app.ui, "layers"));
}

#[test]
fn independently_reopened_tab_is_not_restored_by_the_group_key() {
    let mut h = Harness::new();
    h.f7();
    assert!(showing(&h.app.ui, "layers"));
    h.f7();
    assert!(["properties", "layers", "libraries"].iter().all(|panel| h.hidden(panel)));
    assert!(group_hidden_all(&h));
    h.app.run("window.panel.activate", json!({"panel": "libraries"})).unwrap();
    assert!(h.layout().contains(&"libraries".to_string()));
    assert!(!h.hidden("libraries"));
    assert!(["properties", "layers"].iter().all(|panel| h.hidden(panel)));
    h.app.run("window.panel.close", json!({"panel": "libraries"})).unwrap();
    assert!(h.hidden("libraries"));
    assert!(!h.layout().contains(&"libraries".to_string()));
    h.f7();
    assert_eq!(group_of(&h.layout(), &"layers".into()), ["properties", "layers"]);
    assert!(!h.layout().contains(&"libraries".to_string()));
    assert!(showing(&h.app.ui, "layers"));
}

#[test]
fn new_window_panel_cascade_keeps_the_baseline_size_constraints() {
    let mut h = Harness::new();
    let mut space = command_space(&h.app);
    space.area = Rect::from_min_size(pos2(100.0, 80.0), vec2(240.0, 300.0));
    h.app.dock_rt.space = Some(space);
    h.app.run("window.panel", json!({"panel": "separations", "toggle": true})).unwrap();
    assert!(floating_window(&h.layout(), "separations").is_some());

    let space = command_space(&h.app);
    let preferred = space.size_of(&DragUnit::Panel("imageTrace".to_owned()), None);
    assert!(preferred.x > space.area.width() && preferred.y > space.area.height());
    let baseline = space.place(preferred);
    h.app.run("window.panel", json!({"panel": "imageTrace", "toggle": true})).unwrap();
    let trace = floating_window(&h.layout(), "imageTrace").unwrap().rect;
    assert_eq!(trace.size(), baseline.size(), "cascading keeps the size constrained by the original placement");
    assert!(space.area.contains_rect(trace), "the new window stays inside the float area: {trace:?} in {:?}", space.area);
}

#[test]
fn new_window_panels_cascade_and_reopened_panels_keep_their_positions() {
    let mut h = Harness::new();
    let show = |h: &mut Harness, panel: &str| {
        h.app.run("window.panel", json!({"panel": panel, "toggle": true})).unwrap();
        floating_window(&h.layout(), panel).unwrap().rect
    };
    let trace = show(&mut h, "imageTrace");
    let preview = show(&mut h, "separations");
    assert!(!preview.contains(trace.min), "the second panel must leave the first title bar visible: {trace:?} under {preview:?}");

    h.app.run("window.panel.float", json!({"panel": "imageTrace", "x": 180, "y": 100})).unwrap();
    let moved = floating_window(&h.layout(), "imageTrace").unwrap().rect;
    assert_ne!(moved.min, trace.min);
    h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
    assert_eq!(show(&mut h, "imageTrace"), moved, "reopening a placed panel restores its chosen position");
}

/// The rect `panel`'s floating window has in the layout.
fn float_rect(h: &Harness, panel: &str) -> Rect {
    floating_window(&h.layout(), panel).unwrap_or_else(|| panic!("{panel} floats")).rect
}

/// The record of a floating window at `rect` with an optional native placement.
fn float_record(rect: Rect, native: Option<Placement>) -> FloatRect {
    FloatRect { rect: [rect.min.x, rect.min.y, rect.width(), rect.height()], native }
}

/// A native placement with a known position and size.
fn float_placement(rect: Rect) -> Placement {
    let mut placement = Placement::new(rect.size().into(), 2.0);
    placement.normal.pos = rect.min.into();
    placement.position_px = Some([(rect.min.x * placement.scale).round() as i32, (rect.min.y * placement.scale).round() as i32]);
    placement
}

/// A float command that splits a tab from a floating window uses the tab's usual size.
#[test]
fn a_float_command_splits_a_tab_at_its_usual_size() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let space = command_space(&app);
    let usual_size = space.place(space.size_of(&DragUnit::Panel("gradient".into()), None)).size();

    app.run("window.panel.float", json!({"panel": "stroke", "x": 500, "y": 300, "width": 340, "height": 380})).unwrap();
    app.run("window.panel.float", json!({"panel": "gradient", "onto": "stroke"})).unwrap();
    let shared = floating_window(layout_of(&app.ui), "gradient").expect("gradient floats");
    assert_eq!(shared.panels().count(), 2, "stroke and gradient share a window");
    assert_ne!(shared.rect.size(), usual_size, "the shared window has a size of its own");
    assert_eq!(remembered_float_rect(&app.ui, "gradient", space.area, false), Some(shared.rect), "gradient records the shared window");

    // Simulate the size the dock cached while Gradient was docked after floating at this size.
    let sizes = DockSizes::of(&egui::Context::default());
    app.dock_rt.space = Some(FloatSpace::new(space.area, &sizes).with_panel_size("gradient".into(), shared.rect.size()));
    app.run("window.panel.float", json!({"panel": "gradient"})).unwrap();
    let split = floating_window(layout_of(&app.ui), "gradient").expect("gradient floats");
    assert_eq!(split.panels().count(), 1, "gradient floats alone");
    assert_eq!(split.rect.size(), usual_size, "the split takes gradient's usual size, not the shared window's");
}

/// Float Panel reopens and splits a closed tab at its usual size.
#[test]
fn a_float_command_splits_a_closed_tab_at_its_usual_size() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let space = command_space(&app);
    let panel = "gradient";
    let usual_size = space.place(space.size_of(&DragUnit::Panel(panel.into()), None)).size();

    app.run("window.panel.float", json!({"panel": "stroke", "x": 500, "y": 300, "width": 340, "height": 380})).unwrap();
    app.run("window.panel.float", json!({"panel": panel, "onto": "stroke"})).unwrap();
    let shared = floating_window(layout_of(&app.ui), panel).expect("gradient shares stroke's window");
    assert_eq!(shared.panels().count(), 2, "stroke and gradient share a window");
    let shared_size = shared.rect.size();
    assert_ne!(shared_size, usual_size, "the shared window differs from gradient's usual size");

    app.run("window.panel.close", json!({"panel": panel})).unwrap();
    let layout = layout_of(&app.ui);
    assert!(!layout.contains(&panel.to_owned()), "gradient is closed");
    assert_eq!(window_of(layout, "stroke"), ["stroke"], "stroke stays open in the shared window");
    assert_eq!(
        remembered_float_rect(&app.ui, panel, space.area, false).map(|rect| rect.size()),
        Some(shared_size),
        "gradient remembers the shared window's size"
    );

    app.run("window.panel.float", json!({"panel": panel})).unwrap();
    let split = floating_window(layout_of(&app.ui), panel).expect("gradient floats again");
    assert_eq!(split.panels().count(), 1, "gradient floats alone");
    assert_eq!(split.rect.size(), usual_size, "the split uses gradient's usual size");
}

/// Floats `panel`, resizes its window by dragging its corner, docks it and floats it again with Float Panel: it opens
/// at the size and place it had, not where a first float of it opens.
#[test]
fn a_panel_floated_again_opens_where_it_last_floated() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches", "x": 500, "y": 300, "width": 340, "height": 380})).unwrap();
    h.frames(3);
    let first = float_rect(&h, "swatches");
    let corner = first.right_bottom() - vec2(2.0, 2.0);
    h.drag(corner, corner - vec2(60.0, 50.0));
    let resized = float_rect(&h, "swatches");
    assert!(resized.width() < first.width() && resized.height() < first.height(), "the drag resized the window: {first:?} to {resized:?}");
    h.app.run("window.panel.dock", json!({"panel": "swatches"})).unwrap();
    h.frames(2);
    assert!(floating_window(&h.layout(), "swatches").is_none(), "swatches docked");
    let fresh = command_space(&h.app).place(floating_size("swatches"));
    assert_ne!(fresh, resized, "a first float of swatches would open elsewhere");
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    assert_eq!(float_rect(&h, "swatches"), resized, "swatches opens at its last floating rect");
}

/// Stacking separate floating groups clears the records from their individual windows.
#[test]
fn stacking_floating_groups_clears_their_saved_rects() {
    let mut h = Harness::new();
    let panels = ["swatches", "color"];
    for panel in panels {
        h.app.run("window.panel.float", json!({"panel": panel})).unwrap();
        assert!(h.app.ui.float_rects.contains_key(panel), "{panel} records its own floating window");
    }

    h.app.run("window.panel.float", json!({"panel": "color", "below": "swatches", "group": true})).unwrap();
    let layout = h.layout();
    let window = floating_window(&layout, "swatches").expect("swatches floats");
    assert!(window.panels().any(|panel| panel == "color"), "color joins the swatches window");
    assert_eq!(window.groups().len(), panels.len(), "the panels occupy separate groups in one window");
    for panel in panels {
        assert!(!h.app.ui.float_rects.contains_key(panel), "{panel} loses its individual window record after stacking");
    }
}

/// A docked tab dragged out floats where it is let go, at the size its panel last floated at.
#[test]
fn a_tab_dragged_out_floats_at_its_last_floating_size() {
    let mut h = Harness::new();
    let last = vec2(330.0, 410.0);
    h.app.ui.float_rects.insert("layers".into(), float_record(Rect::from_min_size(pos2(40.0, 50.0), last), None));
    h.frames(2);
    let tab = h.tab("layers").expect("the Layers tab is drawn");
    h.drag(tab.center(), h.canvas().center());
    h.frames(2);
    let rect = float_rect(&h, "layers");
    assert_eq!(rect.size(), last, "the window takes the last floating size");
    assert!(rect.contains(h.canvas().center()), "the window opens where the tab was let go: {rect:?}");
}

/// A tab let go where the dock's default float spot is stays there: the drop is not taken for an Undock.
#[test]
fn a_tab_dropped_at_the_default_spot_stays_there() {
    let mut h = Harness::new();
    let last = Rect::from_min_size(pos2(500.0, 300.0), vec2(640.0, 330.0));
    h.app.ui.float_rects.insert("layers".into(), float_record(last, None));
    h.frames(2);
    let space = h.app.dock_rt.space.clone().expect("the dock has drawn");
    let spot = space.place(last.size());
    let tab = h.tab("layers").expect("the Layers tab is drawn");
    // The pointer holds a dropped window by the middle of its title row.
    h.drag(tab.center(), spot.min + vec2(last.width() * 0.5, space.chrome * 0.5));
    assert_eq!(float_rect(&h, "layers"), spot, "the window opens where the tab was let go");
}

/// A docked tab whose last floating width exceeds the dock area is dragged out at that size capped to the area. Outside
/// a drag the dock has no size for it, so Undock opens it at its usual size.
#[test]
fn a_tab_dragged_out_caps_an_oversized_last_floating_size() {
    let mut h = Harness::new();
    let area = command_space(&h.app).area;
    let last = vec2(area.width() + 200.0, 410.0);
    h.app.ui.float_rects.insert("layers".into(), float_record(Rect::from_min_size(pos2(40.0, 50.0), last), None));
    h.frames(2);
    let space = h.app.dock_rt.space.as_ref().expect("the dock has drawn");
    assert_eq!(space.panel(&"layers".to_owned()), None, "Undock keeps the usual size");
    let tab = h.tab("layers").expect("the Layers tab is drawn");
    h.drag(tab.center(), h.canvas().center());
    let rect = float_rect(&h, "layers");
    assert_eq!(rect.size(), vec2(area.width(), last.y), "the window takes the last floating size, as wide as the area at most");
}

/// In-app Undock moves the float from the float space's first spot to its last floating rect.
/// In-app drops keep the dock's rect, including at the first spot.
#[test]
fn an_undock_at_the_first_spot_moves_to_the_last_floating_rect() {
    let last = Rect::from_min_size(pos2(500.0, 300.0), vec2(280.0, 330.0));
    for dragging in [false, true] {
        let mut h = Harness::new();
        // Stroke and Gradient share a floating window, which the records hold for both.
        h.app
            .run("window.panel.float", json!({"panel": "stroke", "x": last.min.x, "y": last.min.y, "width": last.width(), "height": last.height()}))
            .unwrap();
        h.app.run("window.panel.float", json!({"panel": "gradient", "onto": "stroke"})).unwrap();
        let shared = float_rect(&h, "gradient");
        let space = command_space(&h.app);
        for panel in ["swatches", "brushes", "layers"] {
            h.app.ui.float_rects.insert(panel.into(), float_record(last, None));
        }
        let first_spot = space.place(last.size());
        let drop_spot = last.translate(vec2(-300.0, -150.0));
        let actions = vec![
            Action::float("swatches".to_owned(), first_spot),
            Action::float("brushes".to_owned(), drop_spot),
            Action::move_group("layers".to_owned(), Target::float(first_spot)),
            Action::float("gradient".to_owned(), first_spot),
        ];
        let before = h.layout();
        // As the area installs its pass's edit: without the records the app keeps after a change of its own.
        Arc::make_mut(&mut h.app.ui.dock_workspace).apply_all(actions.clone(), false, |p: &String| permissions(p)).unwrap();
        refloat_at_remembered(&mut h.app, &before, &actions, Some(&space), dragging, false);
        let expected = if dragging { first_spot } else { last };
        assert_eq!(float_rect(&h, "swatches"), expected, "the undocked panel, dragging {dragging}");
        assert_eq!(float_rect(&h, "layers"), expected, "the undocked group, dragging {dragging}");
        assert_eq!(float_rect(&h, "brushes"), drop_spot, "the dropped panel stays where it was let go, dragging {dragging}");
        assert_eq!(float_rect(&h, "gradient"), first_spot, "a tab split off a floating window stays off it, dragging {dragging}");
        assert_eq!(float_rect(&h, "stroke"), shared, "the window it left stays, dragging {dragging}");
    }
}

/// In-app Undock restores the last floating rect when the first spot, placed again from its own size, comes out one
/// rounding step away.
#[test]
fn an_undock_at_a_rounded_first_spot_moves_to_the_last_floating_rect() {
    let mut h = Harness::new();
    let mut space = command_space(&h.app);
    space.area = Rect::from_min_max(pos2(77.3, 0.0), pos2(1077.3, 700.0));
    space.inset = 24.0;
    let first_spot = space.place(vec2(976.0, 330.0));
    assert_ne!(space.place(first_spot.size()), first_spot, "the spot does not survive being placed again");
    let last = Rect::from_min_size(pos2(500.0, 300.0), vec2(280.0, 330.0));
    h.app.ui.float_rects.insert("layers".into(), float_record(last, None));
    let actions = vec![Action::move_group("layers".to_owned(), Target::float(first_spot))];
    let before = h.layout();
    Arc::make_mut(&mut h.app.ui.dock_workspace).apply_all(actions.clone(), false, |p: &String| permissions(p)).unwrap();
    refloat_at_remembered(&mut h.app, &before, &actions, Some(&space), false, false);
    assert_eq!(float_rect(&h, "layers"), last, "the group opens where it last floated");
}

/// A docked panel floated with only some of its geometry given takes the rest from its last floating rect.
#[test]
fn a_remembered_rect_fills_what_a_float_command_leaves_out() {
    let mut h = Harness::new();
    let last = Rect::from_min_size(pos2(420.0, 260.0), vec2(280.0, 330.0));
    h.app.ui.float_rects.insert("swatches".into(), float_record(last, None));
    h.app.run("window.panel.float", json!({"panel": "swatches", "x": 450})).unwrap();
    assert_eq!(float_rect(&h, "swatches"), last.translate(vec2(30.0, 0.0)), "only x changes");
}

/// The place an in-app Float Panel request leaves out fits the requested size inside the dock area, whether the panel
/// is docked or closed. A place it gives stays as given.
#[test]
fn a_remembered_place_fits_the_size_a_float_command_gives() {
    for leave in ["window.panel.dock", "window.panel.close"] {
        let mut h = Harness::new();
        let panel = "swatches";
        let area = command_space(&h.app).area;
        let last = Rect::from_min_size(area.max - vec2(250.0, 330.0), vec2(250.0, 330.0));
        let params = json!({"panel": panel, "x": last.min.x, "y": last.min.y, "width": last.width(), "height": last.height()});
        h.app.run("window.panel.float", params).unwrap();
        h.app.run(leave, json!({"panel": panel})).unwrap();
        h.app.run("window.panel.float", json!({"panel": panel, "width": 400})).unwrap();
        let wider = Rect::from_min_max(pos2(area.max.x - 400.0, last.min.y), last.max);
        assert_eq!(float_rect(&h, panel), wider, "the wider window ends at the dock area's edge after {leave}");

        h.app.run(leave, json!({"panel": panel})).unwrap();
        h.app.run("window.panel.float", json!({"panel": panel, "x": last.min.x, "width": 450})).unwrap();
        let given = Rect::from_min_size(last.min, vec2(450.0, last.height()));
        assert_eq!(float_rect(&h, panel), given, "the x given stays after {leave}");
    }
}

/// Recording a palette uses its native placement until the host switches to in-app floats.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_palette_records_the_geometry_of_its_current_float_mode() {
    let mut h = super::native_tests::Harness::new();
    let panel = "swatches";
    let original = command_space(&h.app).place(floating_size(panel));
    let native = float_placement(original.translate(original.size()));
    let actions = vec![Action::float(panel.to_owned(), original), Action::set_native(panel.to_owned(), Some(native.clone()))];
    apply(&mut h.app, None, actions).unwrap();

    let ctx = h.app.ui_ctx.clone().expect("the host has drawn");
    let window = floating_window(layout_of(&h.app.ui), panel).expect("the panel floats");
    let shown = shown_rect(Some(&ctx), window);
    assert_ne!(shown, original, "the saved native position differs from the in-app rect");
    assert_eq!(h.app.ui.float_rects.get(panel), Some(&float_record(shown, Some(native.clone()))), "an OS window records its placement");

    ctx.set_embed_viewports(true);
    assert!(!float_host(&h.app), "the host now embeds floats");
    remember_float_rects(&mut h.app);
    let window = floating_window(layout_of(&h.app.ui), panel).expect("the panel still floats");
    assert_eq!(window.native.as_ref(), Some(&native), "the layout still carries its previous native placement");
    assert_eq!(h.app.ui.float_rects.get(panel), Some(&float_record(window.rect, None)), "an in-app float records its layout rect alone");
}

/// Window menu, Activate and Float Panel restore native placement when a palette opens again.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reopening_an_os_float_restores_its_native_placement() {
    for (command, close) in [("window.panel", true), ("window.panel.activate", true), ("window.panel.float", true), ("window.panel.float", false)] {
        let mut h = super::native_tests::Harness::new();
        let panel = "swatches";
        let original = command_space(&h.app).place(floating_size(panel));
        apply(&mut h.app, None, vec![Action::float(panel.to_owned(), original)]).unwrap();
        let leave = if close { "window.panel.close" } else { "window.panel.dock" };
        h.app.run(leave, json!({"panel": panel})).unwrap();
        assert!(floating_window(layout_of(&h.app.ui), panel).is_none(), "{leave} removes the float");

        let native = float_placement(original.translate(original.size()));
        h.app.ui.float_rects.insert(panel.into(), float_record(original, Some(native.clone())));
        h.app.run(command, json!({"panel": panel})).unwrap();

        let reopened = floating_window(layout_of(&h.app.ui), panel).expect("the panel floated again");
        assert_eq!(reopened.native.as_ref(), Some(&native), "{command} after {leave} restores the native placement");
    }
}

/// Float Panel with a group preserves the native placement of a reopened palette.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn floating_a_closed_os_group_restores_its_native_placement() {
    let mut h = super::native_tests::Harness::new();
    let panel = "swatches";
    let original = command_space(&h.app).place(floating_size(panel));
    let native = float_placement(original.translate(original.size()));
    let actions = vec![Action::float(panel.to_owned(), original), Action::set_native(panel.to_owned(), Some(native.clone()))];
    apply(&mut h.app, None, actions).unwrap();
    h.app.run("window.panel.close", json!({"panel": panel})).unwrap();
    assert!(floating_window(layout_of(&h.app.ui), panel).is_none(), "closing removes the native float");
    assert_eq!(remembered_native(&h.app.ui, panel, float_host(&h.app)), Some(native.clone()), "closing preserves the placement record");

    let params = json!({"panel": panel, "group": true});
    let result = h.app.run("window.panel.float", params.clone()).unwrap();
    let reopened = floating_window(layout_of(&h.app.ui), panel).expect("the group floated again");
    assert_eq!(reopened.native.as_ref(), Some(&native), "floating the reopened group preserves its native placement");
    assert_eq!(h.app.run("window.panel.float", params).unwrap(), result, "floating the open group returns its current layout");
}

/// A size-only OS float uses the dock's defaults for omitted geometry and accepts a sub-point width.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_size_only_os_float_uses_default_placement() {
    let mut h = super::native_tests::Harness::new();
    let panel = "layers";
    let layout = layout_of(&h.app.ui);
    assert!(layout.contains(&panel.to_owned()) && floating_window(layout, panel).is_none(), "layers starts docked");
    assert!(float_host(&h.app), "the host opens OS windows");
    let space = command_space(&h.app);
    let default = space.place(space.size_of(&DragUnit::Panel(panel.to_owned()), None));
    let saved = Rect::from_min_size(default.max, default.size() * 0.5);
    let native = float_placement(saved);
    h.app.ui.float_rects.insert(panel.into(), float_record(saved, Some(native)));
    let width = 0.5;

    h.app.run("window.panel.float", json!({"panel": panel, "width": width})).expect("a sub-point width works with a saved placement");

    let window = floating_window(layout_of(&h.app.ui), panel).expect("layers floats");
    assert_eq!(window.rect.min, default.min, "the float opens at the default position");
    assert_eq!(window.rect.height(), default.height(), "the omitted height comes from the default rect");
    assert_eq!(window.rect.width(), width, "the float uses the requested width");
    assert!(window.native.is_none(), "the float opens without a saved native placement");
}

/// Docking a palette in the same pass as a native report saves the newest reported geometry.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn docking_an_os_float_remembers_its_latest_native_report() {
    let mut h = super::native_tests::Harness::new();
    let panel = "layers";
    let rect = command_space(&h.app).place(floating_size(panel));
    let old = float_placement(rect);
    let open = vec![Action::float(panel.to_owned(), rect), Action::set_native(panel.to_owned(), Some(old))];
    apply(&mut h.app, None, open).expect("the panel opens as a native float");
    let before = layout_of(&h.app.ui).clone();
    let mut window = floating_window(&before, panel).expect("the panel was floating").clone();
    assert_eq!(window.groups().len(), 1, "the panel floated in a single group");
    let earlier = float_placement(rect.translate(rect.size()));
    let latest = float_placement(Rect::from_min_size(rect.max + rect.size(), rect.size() * 0.5));
    let actions = [Action::set_native(panel.to_owned(), Some(earlier)), Action::set_native(panel.to_owned(), Some(latest.clone()))];

    h.app.run("window.panel.dock", json!({"panel": panel})).expect("the panel docks");
    let after = layout_of(&h.app.ui).clone();
    assert!(after.contains(&panel.to_owned()) && floating_window(&after, panel).is_none(), "the panel is now docked");
    let ctx = h.app.ui_ctx.as_ref().expect("the host has drawn");
    window.native = Some(latest.clone());
    let updated = shown_rect(Some(ctx), &window);

    remember_departed_native_floats(&mut h.app.ui.float_rects, ctx, &before, &after, &[], &actions);

    assert_eq!(h.app.ui.float_rects.get(panel), Some(&float_record(updated, Some(latest))), "the record uses the latest native report");
}

/// A native Undock restores placement at the default spot, while a drag keeps the dock's drop rect.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_native_undock_restores_placement_and_a_drop_keeps_its_rect() {
    for dragging in [false, true] {
        let mut h = super::native_tests::Harness::new();
        let panel = "layers";
        let space = command_space(&h.app);
        let drop = space.place(floating_size(panel) * 0.5);
        let saved = Rect::from_min_size(drop.min, floating_size(panel));
        let native = float_placement(saved.translate(saved.size()));
        h.app.ui.float_rects.insert(panel.into(), float_record(saved, Some(native.clone())));

        let before = layout_of(&h.app.ui).clone();
        let actions = vec![Action::float(panel.to_owned(), drop)];
        Arc::make_mut(&mut h.app.ui.dock_workspace).apply_all(actions.clone(), false, |p: &String| permissions(p)).unwrap();
        let os_windows = float_host(&h.app);
        assert!(os_windows, "the host opens OS windows");
        refloat_at_remembered(&mut h.app, &before, &actions, Some(&space), dragging, os_windows);

        let window = floating_window(layout_of(&h.app.ui), panel).expect("the panel floats");
        assert_eq!(window.rect, if dragging { drop } else { saved }, "the rect, dragging {dragging}");
        assert_eq!(window.native.as_ref(), if dragging { None } else { Some(&native) }, "the placement, dragging {dragging}");
    }
}

/// Window menu and Activate fit the saved float rect inside the dock area in in-app mode.
#[test]
fn reopening_an_in_app_float_uses_its_fitted_remembered_rect() {
    for command in ["window.panel", "window.panel.activate"] {
        let mut h = Harness::new();
        let panel = "swatches";
        let space = command_space(&h.app);
        let original = space.place(floating_size(panel));
        apply(&mut h.app, None, vec![Action::float(panel.to_owned(), original)]).unwrap();
        h.app.run("window.panel.close", json!({"panel": panel})).unwrap();

        let size = original.size() * 0.5;
        let saved = Rect::from_min_size(space.area.max - size * 0.5, size);
        h.app.ui.float_rects.insert(panel.into(), float_record(saved, Some(float_placement(saved))));

        h.app.run(command, json!({"panel": panel})).unwrap();
        let layout = h.layout();
        let reopened = floating_window(&layout, panel).expect("the panel floated again");
        assert_eq!(reopened.rect.size(), saved.size(), "{command} restores the saved size");
        assert_eq!(reopened.rect.max, space.area.max, "{command} fits the saved rect inside the dock area");
        assert!(reopened.native.is_none(), "{command} opens an in-app float without native placement");
    }
}

/// Window menu and Float Panel reopen an oversized closed palette at its default rect in the smaller dock area.
#[test]
fn reopening_an_oversized_in_app_float_uses_its_default_rect() {
    for command in ["window.panel", "window.panel.float"] {
        let mut h = Harness::new();
        let panel = "swatches";
        let mut space = command_space(&h.app);
        let original = space.place(space.area.size());
        apply(&mut h.app, None, vec![Action::float(panel.to_owned(), original)]).unwrap();
        h.app.run("window.panel.close", json!({"panel": panel})).unwrap();

        space.area = Rect::from_min_size(space.area.min, original.size() * 0.5);
        h.app.dock_rt.space = Some(space);
        let space = command_space(&h.app);
        let default_rect = space.place(space.size_of(&DragUnit::Panel(panel.to_owned()), None));

        h.app.run(command, json!({"panel": panel})).unwrap();
        let reopened = float_rect(&h, panel);
        assert!(space.area.contains_rect(reopened), "{command} keeps the reopened palette inside the smaller dock area");
        assert_eq!(reopened, default_rect, "{command} uses the default rect for the reopened palette");
    }
}

/// A remembered rect partly outside the float area moves inside it at its size; one larger than the area is dropped and
/// the panel floats where a first float of it opens.
#[test]
fn a_remembered_rect_that_no_longer_fits_moves_inside_or_falls_back() {
    let mut h = Harness::new();
    let mut space = command_space(&h.app);
    space.area = Rect::from_min_size(pos2(100.0, 80.0), vec2(500.0, 400.0));
    h.app.dock_rt.space = Some(space.clone());
    let outside = Rect::from_min_size(pos2(550.0, 400.0), vec2(200.0, 150.0));
    h.app.ui.float_rects.insert("swatches".into(), float_record(outside, Some(float_placement(outside))));
    assert_eq!(remembered_float_rect(&h.app.ui, "swatches", space.area, true), Some(outside), "OS mode keeps the rect as saved");
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    let window = floating_window(layout_of(&h.app.ui), "swatches").expect("swatches floats");
    assert!(window.native.is_none(), "an in-app float ignores its saved native placement");
    let moved = window.rect;
    assert_eq!(moved.size(), outside.size(), "the window keeps its size");
    assert!(space.area.contains_rect(moved), "the window moved inside the area: {moved:?} in {:?}", space.area);

    let oversized = Rect::from_min_size(pos2(120.0, 100.0), vec2(700.0, 150.0));
    h.app.ui.float_rects.insert("brushes".into(), float_record(oversized, None));
    h.app.run("window.panel.float", json!({"panel": "brushes"})).unwrap();
    let fallback = float_rect(&h, "brushes");
    assert!(fallback.width() < oversized.width(), "a record wider than the area is not used: {fallback:?}");
    assert!(space.area.contains_rect(fallback), "the fallback stays inside the area: {fallback:?}");
}

/// Float Panel uses its usual rect when the saved rect is beyond the dock's coordinate limit.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_out_of_range_saved_rect_does_not_prevent_floating() {
    let mut h = super::native_tests::Harness::new();
    let panel = "layers";
    let space = command_space(&h.app);
    let usual = space.place(space.size_of(&DragUnit::Panel(panel.to_owned()), None));
    let outside = Rect::from_min_size(pos2(2_000_000.0, usual.min.y), usual.size());
    h.app.ui.float_rects.insert(panel.into(), float_record(outside, None));

    assert!(float_host(&h.app), "the host opens OS windows");
    for os_windows in [false, true] {
        assert_eq!(remembered_float_rect(&h.app.ui, panel, space.area, os_windows), None, "ignore the bad rect in OS mode {os_windows}");
    }
    h.app.run("window.panel.float", json!({"panel": panel})).expect("the bad rect does not prevent Float Panel");
    let window = floating_window(layout_of(&h.app.ui), panel).expect("the panel floats");
    assert_eq!(window.rect, usual, "the panel floats at its usual rect");
}

/// Float Panel uses the saved rect and ignores a native placement with zero width.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_zero_width_native_placement_does_not_prevent_floating() {
    let mut h = super::native_tests::Harness::new();
    let panel = "layers";
    let space = command_space(&h.app);
    let usual = space.place(space.size_of(&DragUnit::Panel(panel.to_owned()), None));
    let mut native = float_placement(usual.translate(usual.size()));
    native.normal.size[0] = 0.0;
    h.app.ui.float_rects.insert(panel.into(), float_record(usual, Some(native)));

    assert!(float_host(&h.app), "the host opens OS windows");
    assert_eq!(remembered_native(&h.app.ui, panel, true), None, "ignore the zero-width native placement");
    h.app.run("window.panel.float", json!({"panel": panel})).expect("the bad native placement does not prevent Float Panel");
    let window = floating_window(layout_of(&h.app.ui), panel).expect("the panel floats");
    assert_eq!(window.rect, usual, "the panel floats at its usual rect");
    assert!(window.native.is_none(), "the window opens without the bad native placement");
}

/// UI preferences preserve valid records and other settings when float data is malformed.
/// Both floating modes ignore invalid geometry in decoded records.
#[test]
fn float_rects_load_with_the_ui_state_and_bad_records_are_ignored() {
    let mut ui = UiState { brightness: crate::theme::Brightness::Light, ..UiState::default() };
    let area = HEADLESS_AREA;
    let saved = Rect::from_center_size(area.center(), floating_size("layers"));
    let native = float_placement(saved);
    ui.float_rects.insert("layers".into(), float_record(saved, None));
    ui.float_rects.insert("gradient".into(), float_record(saved, Some(native.clone())));
    let mut serialized = serde_json::to_value(&ui).unwrap();
    assert!(serialized["float_rects"]["layers"].get("native").is_none(), "the in-app record omits native placement");
    serialized["float_rects"]["brushes"] = json!({"rect": [1, 2, 3]});
    serialized["float_rects"]["stroke"] = json!({"rect": [420, 260, 0, 330]});
    serialized["float_rects"]["color"] = json!({"rect": [2_000_000, 260, 280, 330]});
    let mut loaded = UiState::read_preferences(&serde_json::to_vec(&serialized).unwrap()).expect("preferences load with a malformed record").ui;
    assert_eq!(loaded.float_rects, ui.float_rects, "valid floating records load, and malformed or unusable entries are dropped");
    assert_eq!(loaded.brightness, ui.brightness, "a malformed floating record leaves the saved brightness intact");
    assert_eq!(remembered_native(&loaded, "gradient", true), Some(native), "the native record keeps its placement");
    assert_eq!(remembered_float_rect(&loaded, "layers", area, true), Some(saved), "an in-app rect can also open an OS float");

    serialized["float_rects"] = json!([]);
    let non_map = UiState::read_preferences(&serde_json::to_vec(&serialized).unwrap()).expect("preferences load with a non-map float field").ui;
    assert!(non_map.float_rects.is_empty(), "a non-map float field loads as an empty map");
    assert_eq!(non_map.brightness, ui.brightness, "a non-map float field leaves the saved brightness intact");

    loaded.float_rects.insert("brushes".into(), float_record(Rect::from_min_size(saved.min, vec2(-saved.width(), saved.height())), None));
    loaded.float_rects.insert("swatches".into(), float_record(Rect::from_min_size(saved.min, vec2(f32::NAN, saved.height())), None));
    loaded.float_rects.insert("stroke".into(), float_record(Rect::from_min_size(saved.min, vec2(saved.width(), 0.0)), None));
    for os_windows in [true, false] {
        for panel in ["swatches", "brushes", "stroke", "color"] {
            assert_eq!(remembered_float_rect(&loaded, panel, area, os_windows), None, "{panel}, OS windows {os_windows}");
        }
    }
}

#[test]
fn showing_a_hidden_floating_group_returns_its_window_panels() {
    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "layers", "group": true})).unwrap();
    h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
    h.frame(vec![]);
    h.f7();
    assert!(floating_window(&h.layout(), "layers").is_none());
    let reply = h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    assert_eq!(reply, json!({"floating": ["properties", "layers", "libraries"]}), "only the restored window's panels");
}

/// Presentation Mode hides every panel: no panel is checked, `window.panel` fails and changes
/// nothing, and F7 is ignored. The other full screen modes show the panels as Normal does.
#[test]
fn presentation_panel_command_reports_unavailable_without_mutating_layout() {
    let mut h = Harness::new();
    let item = window_layers();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    h.app.run("window.panel.close", json!({"panel": "swatches"})).unwrap();
    h.app.run("view.presentation", json!({})).unwrap();
    assert_eq!(h.app.ui.screen_mode, 3);
    assert_eq!(checked(&h, &item), Some(false), "no check mark in Presentation Mode");
    let state = |h: &Harness| (h.layout(), panels_shown(&h.app), h.app.ui.open_panel.clone(), h.app.ui.dock_workspace.hidden().len());
    let before = state(&h);
    for params in [item.clone(), json!({"panel": "layers"}), json!({"panel": "swatches"}), json!({"panel": "brushes"})] {
        let error = h.app.run("window.panel", params.clone()).unwrap_err();
        assert_eq!(error, "panels can't be shown in Presentation Mode", "{params}");
        assert_eq!(state(&h), before, "{params} changed nothing");
    }
    h.f7();
    assert_eq!(h.app.ui.screen_mode, 3);
    assert_eq!(h.layout(), before.0, "F7 is ignored");
    for mode in [1, 2] {
        h.app.run("view.screenMode", json!({"mode": mode})).unwrap();
        assert_eq!(checked(&h, &item), Some(true), "mode {mode}");
        h.app.run("window.panel", item.clone()).unwrap();
        assert!(!visible(&h.app, "layers"), "mode {mode}: the checked item hides the panel");
        h.app.run("window.panel", item.clone()).unwrap();
        assert!(visible(&h.app, "layers"), "mode {mode}: and shows it again");
    }
}

#[test]
fn other_function_keys_and_keyboard_guards_keep_their_routes() {
    let mut h = Harness::new();
    h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
    let platform = crate::keymap::platform();
    let keymap = commands::keymap(&h.ctx).expect("a frame ran");
    for (chord, command) in [("F8", "ui.symbolOptions"), ("F12", "file.revert")] {
        let want = Trigger::parse(chord).expect("a trigger").effective(platform);
        assert!(keymap.bindings(&CommandRef::new(command)).iter().any(|b| b.trigger.effective(platform) == want), "{chord} runs {command}");
    }
    h.app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    h.press(egui::Key::F8, egui::Modifiers::NONE);
    assert!(h.app.any_dialog_open(), "F8 opens the Symbol Options dialog");
    answer(&mut h.app, true);
    assert_eq!(h.app.session.doc().unwrap().doc.symbols.len(), 1);
    crate::menus::invoke(&mut h.app, "view.rotate", json!({}));
    assert!(h.app.any_dialog_open());
    h.f7();
    assert!(showing(&h.app.ui, "layers"), "F7 does nothing while a dialog is open");
    answer(&mut h.app, false);

    // The Layers panel's search field, clicked once the dialog has gone: it has the keys until a click on the canvas
    // takes them.
    h.frames(2);
    let field = h.text_field("Search layers").expect("the Layers panel's search field");
    h.click(field);
    h.f7();
    assert!(showing(&h.app.ui, "layers"), "F7 does nothing while a text field has focus");
    let canvas = h.canvas();
    h.click(canvas.right_bottom() - vec2(20.0, 20.0));
    h.f7();
    assert!(!showing(&h.app.ui, "layers"), "F7 toggles when the field releases focus");

    let dir = vectorcraft_testkit::temp_dir("panel-shortcut-revert");
    let path = dir.join(format!("panel-shortcut-revert-{}.vectorcraft", std::process::id()));
    let services = crate::Services {
        read: Some(Box::new(|p| std::fs::read(p).map_err(|e| e.to_string()))),
        write: Some(Box::new(|p, data| std::fs::write(p, data).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut saved = VectorcraftApp::new(Session::new(), services);
    saved.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    saved.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    saved.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
    saved.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 20, "height": 20})).unwrap();
    assert_eq!(saved.session.doc().unwrap().doc.node_count(), 3);
    let ctx = crate::testing::ui_context();
    let key = Event::Key { key: egui::Key::F12, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    // The first frame builds the keymap the press goes through.
    key_frame(&mut saved, &ctx, vec![]);
    key_frame(&mut saved, &ctx, vec![key]);
    assert!(saved.any_dialog_open(), "F12 asks before reverting");
    answer(&mut saved, true);
    assert_eq!(saved.session.doc().unwrap().doc.node_count(), 2, "F12 reloads the saved document");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Each panel with display sizes steps through them and the smallest size goes back to the largest.
#[test]
fn cycle_options_steps_through_the_sizes_and_returns_to_the_largest() {
    let mut h = Harness::new();
    for panel in ["align", "attributes", "color", "gradient", "info", "stroke", "transform"] {
        let r = h.app.run("window.panel.cycleOptions", json!({"panel": panel})).unwrap();
        assert_eq!(r, json!({"panel": panel, "size": 1, "sizes": 2}), "{panel}");
        let r = h.app.run("window.panel.cycleOptions", json!({"panel": panel})).unwrap();
        assert_eq!(r["size"], 0, "{panel}");
    }
    // The Flattener Preview's options start hidden: its first step shows them.
    assert!(!h.app.ui.flattener_preview.show_options);
    let r = h.app.run("window.panel.cycleOptions", json!({"panel": "Flattener Preview"})).unwrap();
    assert_eq!(r, json!({"panel": crate::panels::flattener_preview::ID, "size": 0, "sizes": 2}));
    assert!(h.app.ui.flattener_preview.show_options);
    h.app.run("window.panel.cycleOptions", json!({"panel": crate::panels::flattener_preview::ID})).unwrap();
    assert!(!h.app.ui.flattener_preview.show_options);
    // Transparency: thumbnails and options, thumbnails alone, neither, and back.
    for size in [1, 2, 0] {
        let r = h.app.run("window.panel.cycleOptions", json!({"panel": "transparency"})).unwrap();
        assert_eq!((r["size"].clone(), r["sizes"].clone()), (json!(size), json!(3)));
    }
    // Thumbnails hidden with the options shown matches no size, so the next step is the largest.
    h.app.ui.transparency_panel.hide_thumbs = true;
    assert_eq!(h.app.run("window.panel.cycleOptions", json!({"panel": "transparency"})).unwrap()["size"], 0);
    assert!(!h.app.ui.transparency_panel.hide_thumbs, "the largest size shows the thumbnails");
}

/// Menu state, tooltip previews and cycling must refer to the flags the panels render.
#[test]
fn cycle_options_uses_rendered_panel_flags() {
    let mut h = Harness::new();
    h.app.run("text.create", json!({"x": 20, "y": 50, "text": "Options"})).unwrap();
    for panel in ["character", "paragraph", "stroke", "transparency"] {
        let hidden = |app: &VectorcraftApp| match panel {
            "character" => app.ui.character_hide_options,
            "paragraph" => app.ui.paragraph_hide_options,
            "stroke" => app.ui.stroke_panel.hide_options,
            _ => app.ui.transparency_panel.hide_options,
        };
        match panel {
            "character" => h.app.ui.character_hide_options = true,
            "paragraph" => h.app.ui.paragraph_hide_options = true,
            "stroke" => h.app.ui.stroke_panel.hide_options = true,
            _ => h.app.ui.transparency_panel.hide_options = true,
        }
        // Start with the panel menu's hidden-options state, independently of the old keys.
        let transparency = panel == "transparency";
        let action = if transparency { "Hide thumbnails" } else { "Show all options" };
        assert_eq!(sizes::button(&h.app, panel).unwrap().1.text.as_str(), action, "{panel}");
        let params = json!({"panel": panel});
        h.app.run("window.panel.cycleOptions", params.clone()).unwrap();
        if transparency {
            assert!(hidden(&h.app));
            assert!(h.app.ui.transparency_panel.hide_thumbs);
            h.app.run("window.panel.cycleOptions", params.clone()).unwrap();
            assert!(!h.app.ui.transparency_panel.hide_thumbs);
        }
        assert!(!hidden(&h.app), "{panel}: cycling restores rendered options");
        assert_eq!(sizes::button(&h.app, panel).unwrap().1.text.as_str(), "Show fewer options");
        h.app.run("window.panel.cycleOptions", params).unwrap();
        assert!(hidden(&h.app), "{panel}: cycling hides rendered options");
        let before = hidden(&h.app);
        assert!(h.app.run("window.panel.cycleOptions", json!({"panel": "unknown"})).is_err());
        assert_eq!(hidden(&h.app), before, "a rejected command leaves options alone");
    }
}

/// With no text selected Paragraph has nothing to lay out, so its size stays, while Character sets
/// new type and changes size. With text selected both do.
#[test]
fn text_panels_cycle_display_sizes_only_with_text_to_set() {
    use egui::accesskit::Role;

    for (panel, title) in [("character", "Character"), ("paragraph", "Paragraph")] {
        let hidden = |app: &VectorcraftApp| {
            if panel == "character" { app.ui.character_hide_options } else { app.ui.paragraph_hide_options }
        };
        let mut h = Harness::new();
        let params = json!({"panel": panel});
        h.app.run("window.panel.dock", json!({"panel": panel, "onto": "layers"})).unwrap();
        h.app.run("window.panel.activate", params.clone()).unwrap();
        h.frames(3);
        let button = |h: &Harness| {
            let tab = h.named(title, Role::Tab).expect("the active panel tab");
            h.nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("Cycle Display Sizes"))
                .filter_map(|(_, node)| {
                    let b = node.bounds()?;
                    let center = pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
                    (tab.y_range().contains(center.y) && center.x >= tab.right()).then_some((node.is_disabled(), center))
                })
                .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))
                .expect("the active panel has a display-size button")
        };
        let (disabled, point) = button(&h);
        if panel == "character" {
            assert!(!disabled, "the panel shows new type's settings");
            h.click(point);
            assert!(hidden(&h.app));
            h.app.run("window.panel.cycleOptions", params.clone()).unwrap();
            assert!(!hidden(&h.app));
        } else {
            assert!(disabled, "{panel} cannot change size without selected text");
            h.click(point);
            assert!(!hidden(&h.app), "clicking the disabled button keeps the panel's saved size");
            assert!(h.app.run("window.panel.cycleOptions", params.clone()).is_err(), "{panel} has no text to lay out");
            assert!(!hidden(&h.app), "{panel} did not change its saved size");
            let (_, tooltip) = sizes::button(&h.app, panel).unwrap();
            assert_eq!(tooltip.disabled_text.unwrap().as_str(), "Select text to change this panel's size");
        }
        let id = h.app.run("text.create", json!({"x": 20, "y": 50, "text": "AVAX"})).unwrap()["id"].clone();
        h.app.run("select.set", json!({"ids": [id]})).unwrap();
        h.frames(3);
        let (disabled, point) = button(&h);
        assert!(!disabled, "{panel} can change size with selected text");
        assert_eq!(sizes::button(&h.app, panel).unwrap().1.text.as_str(), "Show fewer options");
        h.click(point);
        assert!(hidden(&h.app));
        assert_eq!(sizes::button(&h.app, panel).unwrap().1.text.as_str(), "Show all options");
        assert_eq!(h.app.run("window.panel.cycleOptions", params).unwrap()["size"], 0);
    }
}

/// Text options remain available in text contexts without highlighted characters.
#[test]
fn text_panel_sizes_accept_caret_and_group_text_contexts() {
    for panel in ["character", "paragraph"] {
        let mut h = Harness::new();
        let hidden = |app: &VectorcraftApp| {
            if panel == "character" { app.ui.character_hide_options } else { app.ui.paragraph_hide_options }
        };
        let id = h.app.run("text.create", json!({"x": 20, "y": 50, "text": "Context"})).unwrap()["id"].clone();
        h.app.select_tool("type");
        h.app.session.apply_actions(vec![vectorcraft_tools::Action::Notify("text.editNew".into())]).unwrap();
        h.app.session.set_tool_option("select", &json!({"start": 2, "end": 2}));
        assert_eq!(crate::panels::character::text_editing(&h.app).map(|(_, a, b)| (a, b)), Some((2, 2)));
        let params = json!({"panel": panel});
        assert!(sizes::button(&h.app, panel).unwrap().0);
        h.app.run("window.panel.cycleOptions", params.clone()).unwrap();
        assert!(hidden(&h.app));
        h.app.select_tool("selection");
        let shape = h.app.run("shape.ellipse", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
        h.app.run("select.set", json!({"ids": [id, shape]})).unwrap();
        h.app.run("object.group", json!({})).unwrap();
        assert!(sizes::button(&h.app, panel).unwrap().0);
        h.app.run("window.panel.cycleOptions", params.clone()).unwrap();
        assert!(!hidden(&h.app));
        h.app.run("select.none", json!({})).unwrap();
        // Character sets new type then.
        let new_type = panel == "character";
        assert_eq!(sizes::button(&h.app, panel).unwrap().0, new_type);
        assert_eq!(h.app.run("window.panel.cycleOptions", params).is_ok(), new_type);
        assert_eq!(hidden(&h.app), new_type);
    }
}

#[test]
fn panels_without_visible_options_do_not_cycle_display_sizes() {
    let mut h = Harness::new();
    h.app.select_tool("artboard");
    assert!(h.app.run("window.panel.cycleOptions", json!({"panel": "transform"})).is_err());
    assert!(!crate::panels::part_hidden(&h.app, "xf-hide-options"));
    assert!(!sizes::button(&h.app, "transform").unwrap().0);
    h.app.select_tool("selection");
    h.app.run("guide.add", json!({"vertical": true, "pos": 120})).unwrap();
    h.app.run("guide.select", json!({"indexes": [0]})).unwrap();
    assert!(!sizes::button(&h.app, "transform").unwrap().0);
    assert!(h.app.run("window.panel.cycleOptions", json!({"panel": "transform"})).is_err());
    assert!(!crate::panels::part_hidden(&h.app, "xf-hide-options"));
    h.app.run("guide.select", json!({"indexes": []})).unwrap();
    assert!(sizes::button(&h.app, "transform").unwrap().0);
    h.app.run("window.panel.cycleOptions", json!({"panel": "transform"})).unwrap();
    assert!(crate::panels::part_hidden(&h.app, "xf-hide-options"));
    h.app.run("file.close", json!({})).unwrap();
    let dialog = crate::tests::picks::open_dialogs(&h.app).last().expect("the guide edit needs a save decision").id;
    crate::tests::picks::answer_dialog(&mut h.app, dialog, &[("choice", json!("dontSave"))], true);
    assert!(h.app.session.active().is_none(), "the test document closed without saving");
    for panel in ["transform", crate::panels::flattener_preview::ID] {
        assert!(!sizes::button(&h.app, panel).unwrap().0);
        assert!(h.app.run("window.panel.cycleOptions", json!({"panel": panel})).is_err(), "{panel} requires a document");
    }
}

/// #14310: Align has display sizes and Pathfinder has none. Bringing either to the front of a group they share, docked,
/// floating or in an icon column's flyout, leaves both tabs where they were, with the button after them.
#[test]
fn tabs_keep_their_places_when_only_some_panels_have_display_sizes() {
    let onto_align = || json!({"panel": "pathfinder", "onto": "align"});
    let docks = vec![("window.panel.dock", json!({"panel": "align", "below": "layers"})), ("window.panel.dock", onto_align())];
    let floats = vec![("window.panel.float", json!({"panel": "align"})), ("window.panel.float", onto_align())];
    // The default icon column holds Transform, Align and Pathfinder in one group.
    let flyout = vec![("window.panel.close", json!({"panel": "transform"}))];
    for (place, setup) in [("docked", docks), ("floating", floats), ("flyout", flyout)] {
        let mut h = Harness::new();
        for (command, params) in setup {
            h.app.run(command, params).unwrap_or_else(|error| panic!("{place}: {error}"));
        }
        h.frames(3);
        let mut tabs_with = |front: &str| {
            h.app.run("window.panel.activate", json!({"panel": front})).unwrap();
            h.frames(3);
            let button = h.node_named("Cycle Display Sizes").filter(|_| front == "align").and_then(|node| node.bounds());
            let tabs =
                ["align", "pathfinder"].map(|panel| h.tab(panel).unwrap_or_else(|| panic!("{place}: the {panel} tab shows with {front} in front")));
            (tabs, button)
        };
        let (with_align, button) = tabs_with("align");
        let button = button.unwrap_or_else(|| panic!("{place}: Align in front shows its display-size button"));
        for tab in with_align {
            assert!(tab.right() <= button.x0 as f32 + 0.5, "{place}: the tab {tab:?} is before the button {button:?}");
        }
        let (with_pathfinder, _) = tabs_with("pathfinder");
        for (before, after) in with_align.into_iter().zip(with_pathfinder) {
            assert!((before.left() - after.left()).abs() < 0.5, "{place}: the tab moved from {before:?} to {after:?}");
            assert!((before.right() - after.right()).abs() < 0.5, "{place}: the tab was resized from {before:?} to {after:?}");
        }
    }
}

/// In a docked group too narrow for its tabs, the display-size button stays whole beside them: it is clear of every tab
/// and of the panel menu button, and a click near either side of it changes the panel's size.
#[test]
fn the_display_size_button_takes_clicks_in_a_narrow_crowded_group() {
    use egui::accesskit::Role;

    let mut h = Harness::new();
    let docks = [
        json!({"panel": "transform", "below": "layers"}),
        json!({"panel": "align", "onto": "transform"}),
        json!({"panel": "pathfinder", "onto": "align"}),
    ];
    for params in docks {
        h.app.run("window.panel.dock", params).unwrap();
    }
    h.app.run("window.panel.activate", json!({"panel": "align"})).unwrap();
    for wider in [0.0, 10.0, 20.0, 40.0] {
        let mut layout = h.layout();
        for column in end_dock_mut(&mut layout).expect("the default layout has an end dock").iter_mut().filter(|column| !column.iconic) {
            column.width = Some(PANEL_MIN_WIDTH + wider);
        }
        h.set_layout(layout);
        h.frames(3);
        let button = h.named("Cycle Display Sizes", Role::Button).expect("Align in front shows its display-size button");
        for panel in ["transform", "align", "pathfinder"] {
            if let Some(tab) = h.tab(panel) {
                assert!(tab.right() <= button.left() + 0.5, "{wider} points over the least: the tab {tab:?} is before the button {button:?}");
            }
        }
        let on_line = |r: &Rect| r.y_range().contains(button.center().y) && r.left() > button.center().x;
        let menus: Vec<Rect> = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button && node.label() == Some("Panel Menu"))
            .filter_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
            .filter(on_line)
            .collect();
        assert!(!menus.is_empty(), "the group's panel menu button follows the display-size button");
        for menu in menus {
            assert!(button.right() <= menu.left() + 0.5, "{wider} points over the least: the button {button:?} is before the menu {menu:?}");
        }
        for x in [button.left() + button.width() * 0.1, button.right() - button.width() * 0.1] {
            let hidden = crate::panels::part_hidden(&h.app, "align-hide-options");
            h.click(pos2(x, button.center().y));
            assert_ne!(
                crate::panels::part_hidden(&h.app, "align-hide-options"),
                hidden,
                "{wider} points over the least: a click at {x} on {button:?}"
            );
        }
    }
}

/// The tab strip's Cycle Display Sizes button is named by its label, and no button of a panel's tab
/// strip is named by a command id.
#[test]
fn tab_strip_buttons_are_named_by_their_labels() {
    let mut h = Harness::new();
    h.app.run("window.panel.activate", json!({"panel": "stroke"})).unwrap();
    h.frames(3);
    let buttons: Vec<&str> = h.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).filter_map(|(_, n)| n.label()).collect();
    assert!(buttons.contains(&"Cycle Display Sizes"), "{buttons:?}");
    let ids: Vec<&&str> = buttons.iter().filter(|l| !l.contains(' ') && l.contains('.') && l.starts_with(|c: char| c.is_ascii_lowercase())).collect();
    assert!(ids.is_empty(), "buttons named by a command id: {ids:?}");
}

/// F7 opens the Layers flyout with the key focus on a control of the panel, not in its search field, so a second F7
/// still closes it.
#[test]
fn a_key_opened_flyout_leaves_its_search_field_unfocused() {
    let mut h = Harness::new();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    h.frames(1);
    assert!(in_iconic_column(&h.layout(), "layers"));
    h.f7();
    h.frames(2);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("layers"), "F7 opens the Layers flyout");
    let focused = h.focused_node().map(|node| (node.role(), node.label()));
    assert_eq!(focused, Some((egui::accesskit::Role::Button, Some("Filter"))), "the control after the search field takes the focus");
    h.f7();
    assert_eq!(h.app.ui.open_panel, None, "a second F7 closes the flyout");
}

#[test]
fn selection_properties_focus_reaches_rotate_in_a_collapsed_dock() {
    let mut h = Harness::new();
    let shape = h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap()["id"].clone();
    h.app.run("select.set", json!({"ids": [shape.clone()]})).unwrap();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    h.frames(1);
    h.app.run("window.focusSelectionProperties", json!({})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("properties"));
    h.frame(vec![Event::Text("90".into())]);
    h.frame(vec![Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }]);
    let bounds = h.app.run("document.node", json!({"id": shape, "summary": true})).unwrap()["bounds"].clone();
    assert!((bounds["width"].as_f64().unwrap() - 40.0).abs() < 0.01, "{bounds}");
}

#[test]
fn selection_properties_focus_does_not_survive_a_hidden_flyout() {
    for hide in ["close", "tab", "other-flyout", "minimize", "all", "panels"] {
        let mut h = Harness::new();
        let shape = h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 40})).unwrap()["id"].clone();
        h.app.run("select.set", json!({"ids": [shape]})).unwrap();
        h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
        h.frames(1);
        h.app.run("window.focusSelectionProperties", json!({})).unwrap();
        let hide_panel = |h: &mut Harness| match hide {
            "close" => {
                h.app.run("window.panel", json!({"panel": "properties", "toggle": true})).unwrap();
            }
            "tab" => {
                apply(&mut h.app, None, vec![Action::activate("layers".into())]).unwrap();
            }
            "other-flyout" => {
                h.app.run("window.panel.activate", json!({"panel": "layers"})).unwrap();
            }
            "minimize" => {
                h.app.run("window.panel.minimize", json!({"panel": "properties", "minimized": true})).unwrap();
            }
            "all" => {
                request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Panels);
                h.frames(1);
                assert!(!panels_shown(&h.app));
            }
            _ => {
                request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::PanelsKeepTools);
                h.frames(1);
                assert!(!panels_shown(&h.app));
            }
        };
        hide_panel(&mut h);
        if hide == "minimize" {
            h.app.run("window.panel.minimize", json!({"panel": "properties", "minimized": false})).unwrap();
        }
        reveal_panel(&mut h.app, "properties").unwrap();
        h.frames(3);
        let rotate_focused = |h: &Harness| h.nodes.iter().any(|(id, node)| Some(*id) == h.focus && node.label() == Some("Rotate"));
        assert!(!rotate_focused(&h), "reopening after {hide} must not revive focus");
        hide_panel(&mut h);
        h.app.run("window.focusSelectionProperties", json!({})).unwrap();
        h.app.run("document.node", json!({"id": shape, "summary": true})).unwrap();
        assert!(h.app.run("document.node", json!({"id": "missing"})).is_err());
        h.frames(3);
        assert!(rotate_focused(&h), "a fresh request works after {hide}");
    }
}

/// A click on the icon of a panel with display sizes opens its flyout and leaves the key focus nowhere, so the canvas has
/// the keys: not on the icon, on the Cycle Display Sizes button at the start of the group's tab strip or on a control of
/// the panel's body. A click whose press and release come in one frame leaves it nowhere too.
#[test]
fn an_icon_flyout_opened_by_a_click_leaves_the_keys_to_the_canvas() {
    for one_frame in [false, true] {
        let mut h = Harness::new();
        h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
        h.frames(1);
        assert!(in_iconic_column(&h.layout(), "transform"));
        let at = h.icon("transform").expect("the Transform icon").center();
        if one_frame {
            h.frame(vec![Event::PointerMoved(at)]);
            h.frame(vec![button(at, true), button(at, false)]);
        } else {
            h.click(at);
        }
        h.frames(3);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("transform"), "one frame {one_frame}: the icon opens its flyout");
        assert!(h.node_named("Cycle Display Sizes").is_some(), "the flyout's tab strip shows Cycle Display Sizes");
        let focused = h.ctx.memory(|memory| memory.focused());
        assert_eq!(focused, None, "one frame {one_frame}: no control has the focus: {:?}", h.focused_node());
    }
}

/// Each Tab hides or shows the panels while a document is open, also after it closed the flyout of a clicked icon and
/// after it brought a floating panel back: neither the icon nor the floating panel keeps the key.
#[test]
fn every_tab_hides_or_shows_the_panels_after_a_flyout_or_a_floating_panel() {
    let toggles = |h: &mut Harness, case: &str| {
        let mut shown = panels_shown(&h.app);
        assert!(shown, "{case}: the panels show first");
        for press in 1..=6 {
            h.press(egui::Key::Tab, egui::Modifiers::NONE);
            h.frames(3);
            let now = panels_shown(&h.app);
            assert_ne!(now, shown, "{case}: Tab {press} hides or shows the panels, with the focus on {:?}", h.focused_node());
            shown = now;
        }
    };

    let mut h = Harness::new();
    h.app.run("window.collapseDock", json!({"collapsed": true})).unwrap();
    h.frames(1);
    h.click(h.icon("transform").expect("the Transform icon").center());
    h.frames(3);
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("transform"), "the icon opens its flyout");
    toggles(&mut h, "an open flyout");

    let mut h = Harness::new();
    h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
    h.frames(3);
    h.click(h.tab("swatches").expect("the floating Swatches tab").center());
    h.frames(3);
    toggles(&mut h, "a floating panel");
}

/// A panel the Window menu floats opens tall enough for its content: every control of Asset Export
/// and Fold Lines, every Image Trace control down to the top of its Advanced section, and every
/// control 3D and Materials shows for an extruded object, lies between the body's top and bottom,
/// none scrolled or clipped away. The label of the last of them, the Advanced heading in Image Trace,
/// is painted whole. Image Trace does so in German as well, whose buttons take two lines, and with the
/// settings of Color mode, which has a Palette row.
#[test]
fn window_menu_floats_open_tall_enough_for_their_content() {
    let german = |s: &'static str| crate::i18n::tr(crate::i18n::Lang::from_code("de").unwrap(), s);
    for (panel, title, until, last, language, color) in [
        ("assetExport", "Asset Export", None, "Export", "en", false),
        ("foldLines", "Fold Lines", None, "Fold Preview", "en", false),
        ("imageTrace", "Image Trace", Some("Advanced"), "Advanced", "en", false),
        ("imageTrace", "Image Trace", Some("Advanced"), "Advanced", "en", true),
        ("imageTrace", german("Image Trace"), Some(german("Advanced")), german("Advanced"), "de", false),
        ("imageTrace", german("Image Trace"), Some(german("Advanced")), german("Advanced"), "de", true),
        ("threeD", "3D and Materials", None, "Export 3D Object", "en", false),
    ] {
        let mut h = Harness::new();
        h.app.session.prefs.interface_language = language.into();
        if color {
            trace_in_color(&mut h);
        }
        if panel == "threeD" {
            // A window with room for the whole panel, and an extruded object for it to show.
            h.screen = Rect::from_min_max(Pos2::ZERO, pos2(1600.0, 1200.0));
            h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap();
            h.app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
            h.frames(3);
        }
        h.app.run("window.panel", json!({"panel": panel})).unwrap();
        assert!(floating_window(&h.layout(), panel).is_some(), "{panel} floats");
        h.frames(3);
        let nodes: HashMap<_, _> = h.nodes.iter().map(|(id, node)| (*id, node)).collect();
        let rect =
            |node: &egui::accesskit::Node| node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        let (body_id, body) = h
            .nodes
            .iter()
            .find(|(_, node)| node.role() == egui::accesskit::Role::TabPanel && node.label() == Some(title))
            .and_then(|(id, node)| Some((*id, rect(node)?)))
            .unwrap_or_else(|| panic!("{panel}'s body is drawn"));
        // Every node drawn under the panel's body; its controls are the ones without children.
        let mut drawn = Vec::new();
        let mut stack = vec![body_id];
        while let Some(id) = stack.pop() {
            let Some(node) = nodes.get(&id) else { continue };
            stack.extend(node.children().iter().copied());
            if let Some(r) = rect(node).filter(|r| r.is_positive()) {
                drawn.push((node, r));
            }
        }
        let limit = until.map_or(f32::INFINITY, |section| {
            let found = drawn.iter().find(|(node, _)| node.role() == egui::accesskit::Role::Group && node.label() == Some(section));
            found.unwrap_or_else(|| panic!("{panel} draws its {section} section")).1.top()
        });
        let outside: Vec<_> = drawn
            .iter()
            .filter(|(node, r)| node.children().is_empty() && r.top() <= limit && (r.top() < body.top() - 0.5 || r.bottom() > body.bottom() + 0.5))
            .map(|(node, r)| (node.role(), node.label().map(str::to_owned), *r))
            .collect();
        assert!(outside.is_empty(), "{panel}: controls outside its body {body:?}: {outside:?}");
        // The accessibility bounds are clipped to the scroll area, so a cut off control passes above: the last label is
        // compared as it is painted, against its clip.
        let (text, clip) = painted_text(&h, |text| text == last).unwrap_or_else(|| panic!("{panel}: {last} is painted"));
        assert!(clip.expand(0.5).contains_rect(text), "{panel}: {last} at {text:?} is cut off at {clip:?}");
    }
}

/// Places a small image, half red and half white, and traces it with a preset of Color mode: the traced object stays
/// selected, so the Image Trace panel shows its settings.
fn trace_in_color(h: &mut Harness) {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
    let pixels: Vec<u8> = (0..20 * 20).flat_map(|i| if i % 20 < 10 { [200, 30, 30, 255] } else { [255; 4] }).collect();
    let image = Image::from_raw(20, 20, ChannelLayout::Rgba, SampleType::U8, pixels).unwrap();
    let png = craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap();
    h.app.run("file.place", json!({"name": "half.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    h.app.run("imageTrace.make", json!({"preset": "Auto Color"})).unwrap();
}

/// A window in German with an object traced in Color mode selected: the Image Trace panel needs more height than
/// [`floating_size`] gives it to show its Advanced heading.
fn tall_trace_harness() -> Harness {
    let mut h = Harness::new();
    h.app.session.prefs.interface_language = "de".into();
    trace_in_color(&mut h);
    h.frames(2);
    h
}

/// The new window of Image Trace grows only as far as the float area is tall, and stays inside it.
#[test]
fn a_new_float_grows_no_taller_than_the_float_area() {
    let mut h = tall_trace_harness();
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    h.frames(4);
    let start = floating_size("imageTrace").y;
    let needed = float_rect(&h, "imageTrace").height();
    assert!(needed > start, "the window grew from {start} to {needed}");
    let bars = h.screen.height() - float_area(&h.app).height();

    let mut h = tall_trace_harness();
    h.screen = Rect::from_min_size(Pos2::ZERO, vec2(SCREEN.width(), bars + (start + needed) / 2.0));
    h.frames(3);
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    h.frames(4);
    let (window, area) = (float_rect(&h, "imageTrace"), float_area(&h.app));
    assert!(window.height() > start && window.height() < needed, "{window:?} grew part of the way to {needed}");
    assert!(area.expand(0.5).contains_rect(window), "{window:?} is inside {area:?}");
}

/// A window keeps the height a command gives it, and the height the user left it at when it opens again.
#[test]
fn a_float_with_a_height_of_its_own_does_not_grow() {
    // The height given may be the default height too.
    for height in [300.0, floating_size("imageTrace").y] {
        let window = Rect::from_min_size(pos2(200.0, 100.0), vec2(260.0, height));
        let given = json!({"panel": "imageTrace", "x": 200, "y": 100, "width": 260, "height": height});
        let mut h = tall_trace_harness();
        h.app.run("window.panel.float", given.clone()).unwrap();
        h.frames(4);
        assert_eq!(float_rect(&h, "imageTrace"), window);
        h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
        h.frames(2);
        h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        h.frames(4);
        assert_eq!(float_rect(&h, "imageTrace"), window, "it opens again as it was");
        // Opened at the default size and given a height before it is drawn.
        let mut h = tall_trace_harness();
        h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        h.app.run("window.panel.float", given).unwrap();
        h.frames(4);
        assert_eq!(float_rect(&h, "imageTrace"), window);
        // The same by each layout action that gives a rect.
        let panel = || "imageTrace".to_owned();
        let mut location = craft::behavior::dock::Location::new(None, DockPlacement::tab(None));
        location.floating = Some(window);
        for action in [
            Action::float(panel(), window),
            Action::move_floating(panel(), window),
            Action::move_panel(panel(), Target::float(window)),
            Action::move_group(panel(), Target::float(window)),
            Action::move_column(panel(), Target::float(window)),
            Action::move_window(panel(), Target::float(window)),
            Action::restore(panel(), location),
        ] {
            let mut h = tall_trace_harness();
            h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
            h.app.run("window.panel.layout", json!({"action": action})).unwrap();
            h.frames(4);
            assert_eq!(float_rect(&h, "imageTrace"), window, "{action:?}");
        }
    }
}

/// Adds Stroke to Image Trace's new floating window before it is drawn.
fn add_stroke_to_new_float(h: &mut Harness) {
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    let action = Action::open_at("stroke".to_owned(), "imageTrace".to_owned(), DockPlacement::tab(None));
    h.app.run("window.panel.layout", json!({"action": action})).unwrap();
    assert_eq!(window_of(&h.layout(), "imageTrace").len(), 2);
}

/// A new window that another panel joins before it is drawn keeps its height when that panel closes: a command can have
/// given the shared window that height through either tab.
#[test]
fn a_new_float_that_another_tab_joined_does_not_grow() {
    let window = Rect::from_min_size(pos2(200.0, 100.0), floating_size("imageTrace"));
    let mut h = tall_trace_harness();
    add_stroke_to_new_float(&mut h);
    let action = Action::move_floating("stroke".to_owned(), window);
    h.app.run("window.panel.layout", json!({"action": action})).unwrap();
    h.app.run("window.panel.close", json!({"panel": "stroke"})).unwrap();
    assert_eq!(window_of(&h.layout(), "imageTrace"), ["imageTrace"]);
    h.frames(4);
    assert_eq!(float_rect(&h, "imageTrace"), window);
}

/// A window closed and opened again before it was first drawn still grows: nothing gave it the default height it had.
#[test]
fn a_new_float_closed_before_it_is_drawn_grows_when_it_opens_again() {
    let start = floating_size("imageTrace").y;
    for (show, frames) in [("window.panel", 0), ("window.panel.activate", 0), ("window.panel.activate", 1)] {
        let mut h = tall_trace_harness();
        h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
        h.frames(frames);
        h.app.run(show, json!({"panel": "imageTrace"})).unwrap();
        h.frames(4);
        let height = float_rect(&h, "imageTrace").height();
        assert!(height > start, "{show}, {frames} frames closed: the window grew from {start} to {height}");
    }
}

/// Activating a new window does not size it, so a height or a top given with that command leaves it free to grow.
#[test]
fn activating_a_new_float_with_a_height_does_not_stop_its_growth() {
    let start = floating_size("imageTrace").y;
    for opened in [false, true] {
        let mut h = tall_trace_harness();
        if opened {
            h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        }
        h.app.run("window.panel.activate", json!({"panel": "imageTrace", "y": 100, "height": start})).unwrap();
        assert!(h.app.dock_rt.float_growth.as_ref().is_some_and(|growth| !growth.keeps_top), "opened {opened}");
        h.frames(4);
        let height = float_rect(&h, "imageTrace").height();
        assert!(height > start, "opened {opened}: the window grew from {start} to {height}");
    }
}

/// A window that a workspace brings back keeps the height it was saved with, though the panel waited to grow in a new
/// window of the layout before.
#[test]
fn a_float_of_a_workspace_keeps_its_saved_height() {
    let start = floating_size("imageTrace").y;
    let mut h = tall_trace_harness();
    h.app.run("window.panel.float", json!({"panel": "imageTrace", "x": 200, "y": 100, "width": 260, "height": start})).unwrap();
    h.app.run("window.workspace.new", json!({"name": "My Traces"})).unwrap();
    let saved = float_rect(&h, "imageTrace");
    share_a_window_with_stroke(&mut h);
    h.app.run("window.panel.float", json!({"panel": "imageTrace"})).unwrap();
    assert!(h.app.dock_rt.float_growth.is_some(), "the new window waits to grow");
    h.app.run("window.workspace.reset", json!({})).unwrap();
    h.frames(4);
    assert_eq!(float_rect(&h, "imageTrace"), saved);
}

/// Opening a closed panel before its first draw preserves growth when it returns to a window of its own.
#[test]
fn opening_a_closed_new_float_preserves_growth_when_it_returns_alone() {
    let start = floating_size("imageTrace").y;
    let action = json!({"action": Action::open("imageTrace".to_owned(), None)});
    let activate = json!({"panel": "imageTrace"});
    for (shared, command, params) in [
        (false, "window.panel.layout", &action),
        (true, "window.panel.layout", &action),
        (false, "window.panel.activate", &activate),
        (true, "window.panel.activate", &activate),
    ] {
        let mut h = tall_trace_harness();
        if shared {
            add_stroke_to_new_float(&mut h);
        } else {
            h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        }
        let window = float_rect(&h, "imageTrace");
        assert_eq!(window.height(), start);
        h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
        h.app.run(command, params.clone()).unwrap();
        assert_eq!(float_rect(&h, "imageTrace"), window, "{command}");
        assert_eq!(window_of(&h.layout(), "imageTrace").len(), if shared { 2 } else { 1 }, "{command}");
        if shared {
            h.app.run("window.panel.close", json!({"panel": "stroke"})).unwrap();
        }
        h.frames(4);
        let height = float_rect(&h, "imageTrace").height();
        assert_eq!(height > start, !shared, "{command}: from {start} to {height}, shared: {shared}");
    }
}

/// The Open action on a new window that is not drawn yet only brings its panel to the front: the window still grows.
#[test]
fn opening_a_new_float_again_before_it_is_drawn_preserves_growth() {
    let mut h = tall_trace_harness();
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    let action = Action::open("imageTrace".to_owned(), None);
    h.app.run("window.panel.layout", json!({"action": action})).unwrap();
    h.frames(4);
    let start = floating_size("imageTrace").y;
    let height = float_rect(&h, "imageTrace").height();
    assert!(height > start, "the window grew from {start} to {height}");
}

/// Floats the Stroke panel in a window of its own 380 pt tall and adds Image Trace to it as a tab.
fn share_a_window_with_stroke(h: &mut Harness) {
    h.app.run("window.panel.float", json!({"panel": "stroke", "x": 500, "y": 300, "width": 340, "height": 380})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "imageTrace", "onto": "stroke"})).unwrap();
    h.frames(2);
    assert_eq!(window_of(&h.layout(), "stroke").len(), 2, "Stroke and Image Trace share a window");
    assert!(h.app.ui.float_rects.contains_key("imageTrace"), "the shared window is recorded for Image Trace");
}

/// A tab floated out of a window it shares opens at its default height and grows, though the shared window's rect is
/// remembered for it: while it is open there, after it was closed there, and with a left edge given.
#[test]
fn a_float_split_off_a_shared_window_grows() {
    let start = floating_size("imageTrace").y;
    for (closed, params) in
        [(false, json!({"panel": "imageTrace"})), (true, json!({"panel": "imageTrace"})), (false, json!({"panel": "imageTrace", "x": 200}))]
    {
        let mut h = tall_trace_harness();
        share_a_window_with_stroke(&mut h);
        let shared = float_rect(&h, "stroke");
        if closed {
            h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
            h.frames(2);
        }
        h.app.run("window.panel.float", params.clone()).unwrap();
        h.frames(4);
        assert_eq!(window_of(&h.layout(), "imageTrace"), ["imageTrace"], "it floats alone: closed {closed}, {params}");
        let height = float_rect(&h, "imageTrace").height();
        assert!(height > start, "the window grew from {start} to {height}: closed {closed}, {params}");
        let heading = crate::i18n::tr(crate::i18n::Lang::from_code("de").unwrap(), "Advanced");
        let (text, clip) = painted_text(&h, |text| text == heading).expect("the heading is painted");
        assert!(clip.expand(0.5).contains_rect(text), "{text:?} is cut off at {clip:?}: closed {closed}, {params}");
        assert_eq!(float_rect(&h, "stroke"), shared, "the window it left stays");
    }
}

/// A tab docked from a window it shared floats again at the remembered rect of that window, which it keeps, and one
/// split off with a height keeps that height.
#[test]
fn a_float_that_left_a_shared_window_keeps_a_remembered_or_given_height() {
    let mut h = tall_trace_harness();
    share_a_window_with_stroke(&mut h);
    let shared = float_rect(&h, "stroke");
    h.app.run("window.panel.dock", json!({"panel": "imageTrace"})).unwrap();
    h.frames(2);
    assert!(floating_window(&h.layout(), "imageTrace").is_none(), "Image Trace docked");
    h.app.run("window.panel.float", json!({"panel": "imageTrace"})).unwrap();
    h.frames(4);
    assert_eq!(float_rect(&h, "imageTrace"), shared);

    for height in [300.0, floating_size("imageTrace").y] {
        let mut h = tall_trace_harness();
        share_a_window_with_stroke(&mut h);
        h.app.run("window.panel.float", json!({"panel": "imageTrace", "height": height})).unwrap();
        h.frames(4);
        assert_eq!(float_rect(&h, "imageTrace").height(), height);
    }
}

/// Image Trace added as a tab to a window with the default height, and alone there before the next draw, keeps that
/// height, which was given to the window it joined: whether it was closed before or waited to grow in a window of its own,
/// and whichever command moved it there.
#[test]
fn a_tab_left_alone_in_the_window_it_joined_does_not_grow() {
    let start = floating_size("imageTrace").y;
    let onto = json!({"panel": "imageTrace", "onto": "stroke"});
    let action = Action::move_panel("imageTrace".to_owned(), Target::at("stroke".to_owned(), DockPlacement::tab(None)));
    let open_at = Action::open_at("imageTrace".to_owned(), "stroke".to_owned(), DockPlacement::tab(None));
    for (opened, closed, command, params) in [
        (false, false, "window.panel.float", onto.clone()),
        (true, false, "window.panel.float", onto),
        (true, false, "window.panel.move", json!({"panel": "imageTrace", "anchor": "stroke"})),
        (true, false, "window.panel.layout", json!({"action": action})),
        (true, true, "window.panel.layout", json!({"action": open_at})),
    ] {
        let mut h = tall_trace_harness();
        if opened {
            h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
        }
        if closed {
            h.app.run("window.panel.close", json!({"panel": "imageTrace"})).unwrap();
        }
        h.app.run("window.panel.float", json!({"panel": "stroke", "x": 200, "y": 100, "width": 260, "height": start})).unwrap();
        h.app.run(command, params).unwrap();
        assert_eq!(window_of(&h.layout(), "imageTrace").len(), 2, "it joined the window: opened {opened}, closed {closed}, {command}");
        h.app.run("window.panel.close", json!({"panel": "stroke"})).unwrap();
        assert_eq!(window_of(&h.layout(), "imageTrace"), ["imageTrace"], "it is alone there: opened {opened}, closed {closed}, {command}");
        h.frames(4);
        assert_eq!(float_rect(&h, "imageTrace").height(), start, "opened {opened}, closed {closed}, {command}");
    }
}

/// A window opened at the height of a float area shorter than its default height grows in the room the area has by the
/// time it is first drawn.
#[test]
fn a_new_float_grows_after_the_float_area_does() {
    let mut h = tall_trace_harness();
    let start = floating_size("imageTrace").y;
    let bars = h.screen.height() - float_area(&h.app).height();
    h.screen = Rect::from_min_size(Pos2::ZERO, vec2(SCREEN.width(), bars + start - 20.0));
    h.frames(3);
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    let opened = float_rect(&h, "imageTrace").height();
    assert!(opened < start, "the area caps the window at {opened}");
    h.screen = SCREEN;
    h.frames(4);
    let height = float_rect(&h, "imageTrace").height();
    assert!(height > start, "the window grew from {opened} to {height}");
}

/// The room the panel asks for counts only once it is drawn in a window of its own: a command of the same pass can float
/// it after its body was drawn as a tab.
#[test]
fn a_tab_of_a_shared_window_asks_for_no_room() {
    let mut h = Harness::new();
    share_a_window_with_stroke(&mut h);
    let asked = |h: &mut Harness| {
        let height = floating_size("imageTrace").y;
        h.app.dock_rt.float_growth = Some(FloatGrowth { panel: "imageTrace".into(), height, keeps_top: false, more: None });
        let input = egui::RawInput { screen_rect: Some(SCREEN), ..Default::default() };
        h.ctx.run_ui(input, |ui| ask_float_room(&mut h.app, ui, "imageTrace", SCREEN.bottom() + 50.0)).textures_delta.clear();
        h.app.dock_rt.float_growth.take().unwrap().more.is_some()
    };
    assert!(!asked(&mut h), "a tab of a shared window");
    h.app.run("window.panel.float", json!({"panel": "imageTrace"})).unwrap();
    assert!(asked(&mut h), "alone in its window");
}

/// A new window keeps the top a command gives it, whether before or after it opens: it grows down to the bottom of the
/// float area at most, and not at all where it already passes it.
#[test]
fn a_new_float_grows_down_from_the_top_it_is_given() {
    let mut h = tall_trace_harness();
    let (start, bottom) = (floating_size("imageTrace").y, float_area(&h.app).bottom());
    let top = bottom - start - 10.0;
    h.app.run("window.panel.float", json!({"panel": "imageTrace", "x": 200, "y": top})).unwrap();
    h.frames(4);
    let low = float_rect(&h, "imageTrace");
    assert!((low.top() - top).abs() < 0.5, "{low:?} keeps its top at {top}");
    assert!(low.height() > start && low.bottom() <= bottom + 0.5, "{low:?} grew within {bottom}");

    let mut h = tall_trace_harness();
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "imageTrace", "x": 200, "y": top})).unwrap();
    h.frames(4);
    let low = float_rect(&h, "imageTrace");
    assert!((low.top() - top).abs() < 0.5, "{low:?} is moved to {top}");
    assert!(low.height() > start && low.bottom() <= bottom + 0.5, "{low:?} grew within {bottom}");

    let mut h = tall_trace_harness();
    h.app.run("window.panel.float", json!({"panel": "imageTrace", "x": 200, "y": bottom - start / 2.0})).unwrap();
    h.frames(4);
    assert_eq!(float_rect(&h, "imageTrace").height(), start, "a window past the bottom keeps its height");
}

/// The window grows once, as it opens: it opens in English, whose content fits the default height, and a language and
/// settings that need more room later leave the height alone.
#[test]
fn a_float_that_has_opened_keeps_its_height_as_its_settings_change() {
    let mut h = Harness::new();
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    h.frames(4);
    let opened = float_rect(&h, "imageTrace");
    assert_eq!(opened.height(), floating_size("imageTrace").y, "the content fits as it opens");
    h.app.session.prefs.interface_language = "de".into();
    trace_in_color(&mut h);
    h.frames(4);
    assert_eq!(float_rect(&h, "imageTrace"), opened);
}

/// With the Advanced section closed, the window grows to the heading as well.
#[test]
fn a_new_float_shows_the_heading_of_a_closed_section() {
    let mut h = tall_trace_harness();
    h.app.ui.image_trace_advanced = false;
    h.app.run("window.panel", json!({"panel": "imageTrace"})).unwrap();
    h.frames(4);
    let heading = crate::i18n::tr(crate::i18n::Lang::from_code("de").unwrap(), "Advanced");
    let (text, clip) = painted_text(&h, |text| text == heading).expect("the heading is painted");
    assert!(clip.expand(0.5).contains_rect(text), "{text:?} is cut off at {clip:?}");
}

/// At the size 3D and Materials floats at, the Lighting page of an extruded object shows whole, down to the last button,
/// and the number field of each of its sliders stands on its label's line.
#[test]
fn the_three_d_panel_opens_large_enough_for_its_lighting_page() {
    let mut h = Harness::new();
    h.screen = Rect::from_min_max(Pos2::ZERO, pos2(1600.0, 1200.0));
    h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap();
    h.app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
    h.app.run("window.panel", json!({"panel": "threeD"})).unwrap();
    h.frames(3);
    let tab = h
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::Tab && node.label() == Some("Lighting"))
        .and_then(|(_, node)| node.bounds())
        .expect("the Lighting tab is drawn");
    h.click(pos2((tab.x0 + tab.x1) as f32 / 2.0, (tab.y0 + tab.y1) as f32 / 2.0));
    h.frames(3);
    // What is painted, against its clip: the accessibility bounds are clipped to the scroll area.
    let whole = |label: &str, painted: Option<(Rect, Rect)>| {
        let (text, clip) = painted.unwrap_or_else(|| panic!("{label} is painted"));
        assert!(clip.expand(0.5).contains_rect(text), "{label} at {text:?} is cut off at {clip:?}");
        text
    };
    for label in ["Move Light to Back", "Shadows", "Export 3D Object"] {
        whole(label, painted_text(&h, |text| text == label));
    }
    // Other panels have a Height field too.
    let window = floating_window(&h.layout(), "threeD").expect("the panel floats").rect;
    for label in ["Intensity", "Rotation", "Height", "Softness", "Ambient Light"] {
        // The caption, as the Rotation tab has the same name.
        let caption = whole(label, painted_caption(&h, label));
        let field = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::SpinButton && node.label() == Some(label))
            .filter_map(|(_, node)| node.bounds())
            .find(|field| window.contains(pos2(field.x0 as f32, field.y0 as f32)))
            .unwrap_or_else(|| panic!("{label} has a number field"));
        let line = field.y0 as f32..=field.y1 as f32;
        assert!(line.contains(&caption.center().y), "{label} at {caption:?} is on the line of its field {field:?}");
        assert!(caption.right() <= field.x0 as f32, "{label} at {caption:?} is before its field {field:?}");
    }
}

/// Export 3D Object opens Asset Export large enough to show its export settings, down to the 3D format, above the
/// Export button, and no larger than a small laptop's window.
#[test]
fn export_3d_object_opens_asset_export_with_its_settings_in_view() {
    let mut h = Harness::new();
    h.screen = Rect::from_min_max(Pos2::ZERO, pos2(1366.0, 768.0));
    h.app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 80, "height": 80})).unwrap();
    h.app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
    h.frames(3);
    crate::panels::three_d::export_3d_object(&mut h.app).unwrap();
    h.frames(3);
    let window = floating_window(&h.layout(), "assetExport").expect("the panel floats").rect;
    assert!(h.screen.contains_rect(window), "the panel opens at {window:?}, inside {:?}", h.screen);
    let export = h.nodes.iter().find(|(_, node)| node.label() == Some("Export")).and_then(|(_, node)| node.bounds()).expect("Export is drawn");
    // What is painted, against its clip: the accessibility bounds are clipped to the scroll area, so a cut off row passes.
    for label in ["+ Add Scale", "3D Format:"] {
        let (text, clip) = painted_text(&h, |text| text == label).unwrap_or_else(|| panic!("{label} is painted"));
        assert!(clip.expand(0.5).contains_rect(text), "{label} at {text:?} is cut off at {clip:?}");
        assert!(text.bottom() <= export.y0 as f32 + 0.5, "{label} at {text:?} is above Export at {export:?}");
    }
}

/// In a small laptop's window, shorter than the size 3D and Materials floats at, the panel opens inside the window.
#[test]
fn the_three_d_panel_opens_inside_a_small_window() {
    let mut h = Harness::new();
    h.screen = Rect::from_min_max(Pos2::ZERO, pos2(1366.0, 768.0));
    h.frames(3);
    h.app.run("window.panel", json!({"panel": "threeD"})).unwrap();
    let rect = floating_window(&h.layout(), "threeD").expect("the panel floats").rect;
    assert!(h.screen.contains_rect(rect), "the panel opens at {rect:?}, inside {:?}", h.screen);
}

/// An unknown panel, a panel without display sizes or a missing `panel` is an error, and the
/// panels keep their sizes.
#[test]
fn cycle_options_rejects_panels_without_sizes() {
    let mut h = Harness::new();
    let before = h.layout();
    for (params, error) in [
        (json!({"panel": "nope"}), "unknown panel `nope`"),
        (json!({}), "unknown panel ``"),
        (json!({"panel": 3}), "unknown panel ``"),
        (json!({"panel": "layers"}), "`layers` has no display sizes to cycle"),
        (json!({"panel": "swatches"}), "`swatches` has no display sizes to cycle"),
    ] {
        assert_eq!(h.app.run("window.panel.cycleOptions", params.clone()).unwrap_err(), error, "{params}");
    }
    assert_eq!(h.layout(), before, "a refusal changes nothing");
}

/// The width of the body of the panel titled `title` as the last frame drew it.
fn body_width(h: &Harness, title: &str) -> f32 {
    h.nodes
        .iter()
        .find(|(_, node)| node.role() == egui::accesskit::Role::TabPanel && node.label() == Some(title))
        .and_then(|(_, node)| node.bounds())
        .map(|b| (b.x1 - b.x0) as f32)
        .unwrap_or_else(|| panic!("{title}'s body is drawn"))
}

/// A floating panel stops at its minimum width. Appearance reserves more width for its row controls.
#[test]
fn a_floating_panel_resized_past_the_panel_minimum_stops_at_it() {
    for (panel, title, minimum) in [("stroke", "Stroke", PANEL_MIN_WIDTH), ("appearance", "Appearance", APPEARANCE_MIN_WIDTH)] {
        let mut h = Harness::new();
        h.app.run("window.panel.float", json!({"panel": panel, "x": 300, "y": 200, "width": 400, "height": 300})).unwrap();
        h.frames(3);
        let before = body_width(&h, title);
        assert!((before - 400.0).abs() < 1.0, "{title} keeps a width above its minimum: {before}");
        let rect = floating_window(&h.layout(), panel).unwrap_or_else(|| panic!("{title} floats")).rect;
        let grip = pos2(rect.right() - 1.0, rect.center().y);
        h.drag(grip, grip - vec2(300.0, 0.0));
        let after = body_width(&h, title);
        assert!(after < before - 1.0, "the drag narrowed {title}: {before} to {after}");
        assert!((after - minimum).abs() < 1.0, "{title} stops at {minimum} points: {after}");
    }
}

/// A short docked Repeater form scrolls its last buttons into the visible panel body.
#[test]
fn a_short_repeater_panel_scrolls_its_last_controls_into_view() {
    let mut h = Harness::new();
    h.app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    h.app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
    h.app.run("select.all", json!({})).unwrap();
    h.app.run("object.repeater.make", json!({})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "repeater"})).unwrap();
    h.app.run("window.panel.float", json!({"panel": "transparency", "below": "repeater"})).unwrap();
    h.app.run("window.panel.dock", json!({"panel": "repeater", "column": 1})).unwrap();
    let mut layout = h.layout();
    layout.apply(Action::resize_group("repeater".into(), Some(150.0))).unwrap();
    h.set_layout(layout);
    h.frames(3);
    let body = h.named("Repeater", egui::accesskit::Role::TabPanel).expect("the Repeater body is drawn");
    let footer_visible = |h: &Harness| {
        ["Expand", "Release"]
            .iter()
            .all(|label| h.named(label, egui::accesskit::Role::Button).is_some_and(|rect| rect.is_positive() && body.contains_rect(rect)))
    };
    assert!(!footer_visible(&h), "the form is taller than its visible body {body:?}");
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..10 {
        h.frame(vec![Event::PointerMoved(body.center()), wheel.clone()]);
    }
    h.frames(10);
    assert!(footer_visible(&h), "scrolling brings Expand and Release inside the visible panel body");
}

/// #8307: Swatches with more swatches than fit, floating or docked above Transparency and sized
/// short, keeps its footer buttons inside the panel, and scrolled to its end shows nothing from its
/// list in the strip between those buttons and the panel's bottom edge.
#[test]
fn a_short_swatches_panel_keeps_its_footer_inside_and_its_rows_out_of_the_strip_under_it() {
    for (docked, below, height) in
        [(false, false, None), (false, true, None), (true, false, None), (true, true, None), (true, true, Some(200.0)), (true, true, Some(150.0))]
    {
        let case = format!("docked {docked}, above Transparency {below}, height {height:?}");
        let mut h = Harness::new();
        h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
        if below {
            h.app.run("window.panel.float", json!({"panel": "transparency", "below": "swatches"})).unwrap();
        }
        if docked {
            h.app.run("window.panel.dock", json!({"panel": "swatches", "column": 1})).unwrap();
        }
        if height.is_some() {
            let mut layout = h.layout();
            layout.apply(Action::resize_group("swatches".into(), height)).unwrap();
            h.set_layout(layout);
        }
        h.frames(3);
        footer_strip_shows_no_rows(&mut h, &case);
    }
}

/// Scrolls the Swatches list to its end and checks its footer and the strip under the footer.
fn footer_strip_shows_no_rows(h: &mut Harness, case: &str) {
    let rect = |b: egui::accesskit::Rect| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
    // The wheel turns over the list, or over the panel when it is too short to show any row.
    let named =
        |h: &Harness, role| h.nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some("Swatches")).and_then(|(_, n)| n.bounds()).map(rect);
    let over = named(h, egui::accesskit::Role::ListBox)
        .or_else(|| named(h, egui::accesskit::Role::TabPanel))
        .unwrap_or_else(|| panic!("{case}: the panel is drawn"));
    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -400.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    for _ in 0..10 {
        h.frame(vec![Event::PointerMoved(over.center()), wheel.clone()]);
    }
    h.frames(10);
    let footer = ["Swatch Libraries Menu", "Show Swatch Kinds", "Swatch Options", "Delete Swatch", "New Swatch", "New Color Group"]
        .iter()
        .map(|label| {
            let found = h.nodes.iter().find(|(_, n)| n.label() == Some(*label)).and_then(|(_, n)| n.bounds()).map(rect);
            found.unwrap_or_else(|| panic!("{case}: the footer's {label} button is drawn"))
        })
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::NOTHING);
    let body = named(h, egui::accesskit::Role::TabPanel).unwrap_or_else(|| panic!("{case}: the panel body is drawn"));
    assert!(body.contains_rect(footer), "{case}: the footer buttons {footer:?} lie outside the panel {body:?}");
    // A shape of the list starts above the footer; any part of it seen in the strip is a row showing through.
    let strip = Rect::from_min_max(pos2(body.left(), footer.bottom()), body.right_bottom());
    let transparent = |shape: &egui::Shape| match shape {
        egui::Shape::Noop => true,
        egui::Shape::Rect(r) => r.fill.a() == 0,
        egui::Shape::Mesh(m) => m.vertices.iter().all(|v| v.color.a() == 0),
        _ => false,
    };
    let showing: Vec<Rect> = crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter(|(shape, ..)| !transparent(shape))
        .map(|(shape, transform, clip)| (transform * shape.visual_bounding_rect(), clip))
        .filter(|(bounds, clip)| {
            let seen = clip.intersect(*bounds).intersect(strip);
            bounds.height() < 60.0 && bounds.top() < footer.top() && seen.is_positive() && seen.height() > 0.5
        })
        .map(|(bounds, _)| bounds)
        .collect();
    assert!(showing.is_empty(), "{case}: list shapes show in the strip {strip:?} under the footer: {showing:?}");
}

/// A docked column saved narrower than `PANEL_MIN_WIDTH` is drawn at the minimum.
#[test]
fn a_docked_column_is_never_narrower_than_the_panel_minimum() {
    let mut h = Harness::new();
    let mut layout = h.layout();
    let columns = end_dock_mut(&mut layout).expect("the default layout has an end dock");
    for column in columns.iter_mut().filter(|column| !column.iconic) {
        column.width = Some(100.0);
    }
    h.set_layout(layout);
    h.frames(3);
    assert!(body_width(&h, "Properties") >= PANEL_MIN_WIDTH - 0.5, "saved 100 pt wide: {}", body_width(&h, "Properties"));
}

/// The flyout of a panel taller than the room above the help bar paints nothing over the bar: the window at 150% of a
/// 1440 by 900 screen, where the Gradient panel reaches the foot of the dock.
#[test]
fn a_flyout_at_the_foot_of_the_dock_paints_nothing_over_the_help_bar() {
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(960.0, 600.0));
    let frames = |h: &mut Harness| {
        for _ in 0..4 {
            h.time += 0.5;
            h.run(egui::RawInput { time: Some(h.time), screen_rect: Some(screen), ..Default::default() });
        }
    };
    for panel in ["gradient", "swatches"] {
        let mut h = Harness::new();
        h.app.ui.help_bar = true;
        frames(&mut h);
        let bar = h.nodes.iter().find(|(_, n)| n.label() == Some("Help Bar")).and_then(|(_, n)| n.bounds()).expect("the help bar shows");
        let bar = Rect::from_min_max(pos2(bar.x0 as f32, bar.y0 as f32), pos2(bar.x1 as f32, bar.y1 as f32));
        // What the frame paints inside the bar, clear of its edges.
        let over_bar = |h: &Harness| -> Vec<Rect> {
            crate::tests_labels::painted_shapes(&h.shapes)
                .into_iter()
                .map(|(shape, transform, clip)| (transform * shape.visual_bounding_rect()).intersect(clip).intersect(bar.shrink(1.0)))
                .filter(|shown| shown.is_positive())
                .collect()
        };
        let closed = over_bar(&h);
        assert!(!closed.is_empty(), "{panel}: the help bar paints its text");
        h.app.ui.open_panel = Some(panel.to_owned());
        frames(&mut h);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some(panel), "the flyout is open");
        assert_eq!(over_bar(&h), closed, "{panel}: the flyout paints nothing over the help bar {bar:?}");
    }
}

/// The opaque rects the last frame painted inside `cell`.
fn opaque_rects_in(shapes: &[egui::epaint::ClippedShape], cell: Rect) -> Vec<egui::epaint::RectShape> {
    crate::tests_labels::painted_shapes(shapes)
        .into_iter()
        .filter_map(|(shape, transform, _)| match shape {
            egui::Shape::Rect(r) if r.fill.a() == 255 => {
                let mut r = r.clone();
                r.rect = transform * r.rect;
                cell.expand(0.75).contains_rect(r.rect).then_some(r)
            }
            _ => None,
        })
        .collect()
}

/// The docked Tools card, in each color scheme and at UI Scaling 100% and 200%: its bar and its body keep to the
/// card's rounded top corners. Every opaque surface that reaches a top corner of the card is rounded there at least as
/// much as the card's foot is, so no square corner shows past the bar's rounded one.
#[test]
fn the_docked_tools_card_keeps_its_rounded_top_corners() {
    let near = |a: f32, b: f32| (a - b).abs() <= 0.75;
    for scheme in ["classic", "modern"] {
        for scaling in [1.0, 2.0] {
            let case = format!("{scheme} at {scaling}");
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.session.prefs.ui_color_scheme = scheme.into();
            app.session.prefs.ui_scaling = scaling;
            Arc::make_mut(&mut app.ui.dock_workspace).replace(builtin_workspace(&[], 2));
            let ctx = crate::testing::ui_context();
            let mut shapes = Vec::new();
            for frame in 0..4 {
                let input = egui::RawInput { time: Some(f64::from(frame) * 0.05), screen_rect: Some(SCREEN), ..Default::default() };
                shapes = crate::testing::app_frame(&mut app, &ctx, input).shapes;
            }
            let cell = app.dock_rt.columns.iter().find(|(panel, _)| panel == crate::toolbar::TOOLS).map(|(_, rect)| *rect);
            let cell = cell.unwrap_or_else(|| panic!("{case}: the Tools column is docked"));
            let rects = opaque_rects_in(&shapes, cell);
            // The card's foot: the largest surface in the column with rounded lower corners.
            let foot = rects
                .iter()
                .filter(|r| r.corner_radius.sw > 0 && r.corner_radius.se > 0)
                .max_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
                .unwrap_or_else(|| panic!("{case}: the Tools card is painted: {rects:?}"));
            let spans = |r: &&egui::epaint::RectShape| near(r.rect.left(), foot.rect.left()) && near(r.rect.right(), foot.rect.right());
            let top = rects.iter().filter(spans).map(|r| r.rect.top()).fold(foot.rect.top(), f32::min);
            let at_top: Vec<_> = rects.iter().filter(|r| near(r.rect.top(), top)).collect();
            let left: Vec<_> = at_top.iter().filter(|r| near(r.rect.left(), foot.rect.left())).collect();
            let right: Vec<_> = at_top.iter().filter(|r| near(r.rect.right(), foot.rect.right())).collect();
            assert!(!left.is_empty() && !right.is_empty(), "{case}: the card's top is painted: {at_top:?}");
            for r in left {
                assert!(r.corner_radius.nw >= foot.corner_radius.sw, "{case}: a square corner shows at the card's top left: {r:?}");
            }
            for r in right {
                assert!(r.corner_radius.ne >= foot.corner_radius.se, "{case}: a square corner shows at the card's top right: {r:?}");
            }
        }
    }
}

impl Harness {
    /// The node with key focus in the last frame.
    fn focused_node(&self) -> Option<&egui::accesskit::Node> {
        let focus = self.focus?;
        self.nodes.iter().find(|(id, _)| *id == focus).map(|(_, node)| node)
    }

    /// The first node named `label` in the last frame.
    fn node_named(&self, label: &str) -> Option<&egui::accesskit::Node> {
        self.nodes.iter().map(|(_, node)| node).find(|node| node.label() == Some(label))
    }

    /// Whether key focus is on the tab strip of a panel group: the strip or one of its tabs.
    fn strip_has_focus(&self) -> bool {
        use egui::accesskit::Role;
        self.focused_node().is_some_and(|node| node.role() == Role::Tab && !node.label().is_some_and(|l| l.starts_with("Untitled")))
            || self.focused_node().is_some_and(|node| node.role() == Role::TabList && node.label() == Some("Panels"))
    }

    /// A point on the empty part of the body of the group whose tab strip is `strip`: halfway between the lowest
    /// control the body shows and the body's bottom edge, where a press reaches the group and no control.
    fn empty_body_point(&self, strip: Rect) -> Pos2 {
        use egui::accesskit::Role;
        let bounds =
            |node: &egui::accesskit::Node| node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
        let under_strip = |r: &Rect| r.top() >= strip.bottom() - 0.5 && r.left() < strip.right() && r.right() > strip.left();
        let groups: Vec<Rect> =
            self.nodes.iter().filter(|(_, n)| n.role() == Role::Group).filter_map(|(_, n)| bounds(n)).filter(under_strip).collect();
        let top = groups.iter().map(|r| r.top()).fold(f32::INFINITY, f32::min);
        let body = groups.iter().filter(|r| r.top() - top < 0.5).copied().max_by(|a, b| a.height().total_cmp(&b.height())).expect("the group's body");
        let lowest = self
            .nodes
            .iter()
            .filter_map(|(_, n)| bounds(n))
            .filter(|r| body.contains_rect(*r) && r.height() < body.height() - 1.0)
            .map(|r| r.bottom())
            .fold(body.top(), f32::max);
        assert!(lowest < body.bottom() - 1.0, "the group's body has room under its controls: {body:?}, lowest control ends at {lowest}");
        pos2(body.center().x, (lowest + body.bottom()) / 2.0)
    }
}

/// The tabs of a docked group that does not fit them are reached from the keyboard through the strip's More tabs menu:
/// Tab moves key focus onto the strip, Alt+Down opens the menu with the focus on its first row, the arrow keys move
/// through its rows, Escape closes it and gives the focus back to the strip, and Enter shows the picked panel, with
/// the focus still on the strip. More tabs is announced as a button that opens a menu, expanded only while the menu is
/// open, and Alt+Down opens this menu and not the group's other menus.
#[test]
fn the_overflow_menu_of_a_docked_group_is_reached_and_used_from_the_keyboard() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};

    let mut h = Harness::new();
    let panels =
        "swatches stroke color gradient character paragraph appearance align pathfinder brushes symbols transparency graphicStyles transform";
    for panel in panels.split(' ') {
        h.app.run("window.panel.dock", json!({"panel": panel, "onto": "layers"})).unwrap();
    }
    h.frames(3);
    assert!(showing(&h.app.ui, "transform"), "the last panel docked onto the group shows");
    let more = h.node_named("More tabs").expect("the group's tabs do not fit, so the strip has a More tabs button");
    assert_eq!(more.role(), Role::Button, "More tabs is a button");
    assert_eq!(more.has_popup(), Some(egui::accesskit::HasPopup::Menu), "More tabs announces the menu it opens");
    assert_eq!(more.is_expanded(), Some(false), "More tabs starts collapsed");
    assert!(h.tab("swatches").is_none(), "Swatches is one of the tabs that do not fit");
    let expanded = |h: &Harness| h.node_named("More tabs").and_then(|node| node.is_expanded());
    let menu_focus = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::MenuItem).and_then(|node| node.label()).map(str::to_owned);

    // A press inside the group gives its strip key focus; Shift+Tab leaves the strip and Tab comes back to it.
    let strip = h.named("Panels", Role::TabList).expect("the group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip: {:?}", h.focused_node().map(|n| (n.role(), n.label())));
    h.press(Key::Tab, Modifiers::SHIFT);
    assert!(!h.strip_has_focus(), "Shift+Tab moves the focus off the strip");
    h.press(Key::Tab, Modifiers::NONE);
    assert!(h.strip_has_focus(), "Tab moves the focus back onto the strip");

    // Alt+Down opens the overflow menu, listing the tabs that do not fit, with the focus on a row.
    h.press(Key::ArrowDown, Modifiers::ALT);
    assert_eq!(expanded(&h), Some(true), "More tabs is expanded while its menu is open");
    let first = menu_focus(&h).expect("the focus enters the overflow menu");
    let rows: Vec<&str> = h.nodes.iter().filter(|(_, n)| n.role() == Role::MenuItem).filter_map(|(_, n)| n.label()).collect();
    assert!(rows.contains(&"Swatches"), "the menu lists a tab that does not fit: {rows:?}");
    assert!(first != "Transform" && h.tab(&first).is_none(), "the focused row names a panel whose tab does not fit: {first}");
    h.press(Key::ArrowDown, Modifiers::NONE);
    let second = menu_focus(&h).expect("the focus stays in the menu");
    assert_ne!(second, first, "Down moves the focus to the next row");
    h.press(Key::ArrowUp, Modifiers::NONE);
    assert_eq!(menu_focus(&h).as_deref(), Some(first.as_str()), "Up moves it back");

    // Escape closes the menu and gives the focus back to the strip, with the shown panel unchanged.
    h.press(Key::Escape, Modifiers::NONE);
    assert_eq!(expanded(&h), Some(false), "Escape closes the overflow menu");
    assert!(h.strip_has_focus(), "Escape gives the focus back to the strip");
    assert!(showing(&h.app.ui, "transform"), "Escape picks nothing");

    // Enter on a row shows that panel; its tab is drawn and selected, and the focus stays on the strip.
    h.press(Key::ArrowDown, Modifiers::ALT);
    h.press(Key::ArrowDown, Modifiers::NONE);
    let picked = menu_focus(&h).expect("a row has the focus");
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(1);
    assert_eq!(expanded(&h), Some(false), "Enter closes the overflow menu");
    assert!(!showing(&h.app.ui, "transform"), "the picked panel replaces Transform");
    let tab = h.nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::Tab && n.label() == Some(picked.as_str()));
    assert_eq!(tab.and_then(|n| n.is_selected()), Some(true), "the picked panel's tab, {picked}, is drawn and selected");
    assert!(h.strip_has_focus(), "the focus stays on the strip after the pick");
}

/// A panel picked from a docked group's More tabs menu takes the strip's keyboard focus: the picked tab is the focused
/// node, Space on the strip keeps that panel shown, and Escape from the menu leaves the focus on the picked tab. A tab
/// a command shows takes the focus the same way.
#[test]
fn a_panel_picked_from_more_tabs_takes_the_strips_keyboard_focus() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};

    let mut h = Harness::new();
    let panels =
        "swatches stroke color gradient character paragraph appearance align pathfinder brushes symbols transparency graphicStyles transform";
    for panel in panels.split(' ') {
        h.app.run("window.panel.dock", json!({"panel": panel, "onto": "layers"})).unwrap();
    }
    h.frames(3);
    assert!(showing(&h.app.ui, "transform"), "the last panel docked onto the group shows");
    let focused_tab = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::Tab).and_then(|node| node.label()).map(str::to_owned);
    let menu_focus = |h: &Harness| h.focused_node().filter(|node| node.role() == Role::MenuItem).and_then(|node| node.label()).map(str::to_owned);
    let strip = h.named("Panels", Role::TabList).expect("the group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip");

    h.press(Key::ArrowDown, Modifiers::ALT);
    h.press(Key::ArrowDown, Modifiers::NONE);
    let picked = menu_focus(&h).expect("a row has the focus");
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(1);
    assert!(!showing(&h.app.ui, "transform"), "the picked panel replaces Transform");
    assert_eq!(focused_tab(&h), Some(picked.clone()), "the picked panel's tab has the focus");
    h.press(Key::Space, Modifiers::NONE);
    h.frames(1);
    assert!(!showing(&h.app.ui, "transform"), "Space on the strip does not show Transform again");
    let tab = h.nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::Tab && n.label() == Some(picked.as_str()));
    assert_eq!(tab.and_then(|n| n.is_selected()), Some(true), "Space on the strip keeps {picked} selected");

    h.press(Key::ArrowDown, Modifiers::ALT);
    assert!(menu_focus(&h).is_some(), "a More tabs menu row has the focus before Escape");
    h.press(Key::Escape, Modifiers::NONE);
    h.frames(1);
    assert_eq!(focused_tab(&h), Some(picked), "Escape leaves the focus on the picked tab");

    h.app.run("window.panel.activate", json!({"panel": "transform"})).unwrap();
    h.frames(1);
    assert!(showing(&h.app.ui, "transform"), "the command shows Transform");
    h.press(Key::ArrowDown, Modifiers::ALT);
    assert!(menu_focus(&h).is_some(), "a More tabs menu row has the focus before Escape");
    h.press(Key::Escape, Modifiers::NONE);
    h.frames(1);
    assert_eq!(focused_tab(&h).as_deref(), Some("Transform"), "Escape leaves the focus on the tab a command showed");
}

/// A key that a panel's control takes builds the menus' states again: the control can change what a panel menu row
/// reads without running a command.
#[test]
fn a_key_a_panel_control_takes_rebuilds_the_menus() {
    let mut h = Harness::new();
    // The end of the installed-font scan would build the menus again without the key.
    vectorcraft_text::FontDb::global().family_list();
    h.frames(2);
    let strip = h.named("Panels", egui::accesskit::Role::TabList).expect("a group's tab strip");
    h.click(h.empty_body_point(strip));
    assert!(h.strip_has_focus(), "a press in the group focuses its strip");
    let before = h.app.menus.rebuilds;
    h.press(egui::Key::F20, egui::Modifiers::NONE);
    h.frames(2);
    assert!(h.app.menus.rebuilds > before, "the key the strip took rebuilds the menus");
}

/// A tab group dragged out of the icon column by its grip floats as an expanded panel: its tabs show
/// in the window, and a click on each tab shows that panel.
#[test]
fn a_group_dragged_out_of_the_icon_column_floats_expanded_and_its_tabs_switch() {
    for (icon, tabs) in [("stroke", ["gradient", "transparency", "stroke"]), ("transform", ["align", "pathfinder", "transform"])] {
        let mut h = Harness::new();
        h.click(h.icon(icon).expect("the icon column is drawn").center());
        h.frames(2);
        let tab = h.tab(icon).expect("the flyout's tabs are drawn");
        let grip = h
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some("Move tab group"))
            .filter_map(|(_, node)| node.bounds())
            .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
            // The flyout's grip is on its tab row; the icon column's own grips sit above its icon groups, close by.
            .find(|grip| grip.y_range().contains(tab.center().y) && grip.left() > tab.left())
            .expect("the flyout's grip");
        h.drag(grip.center(), h.canvas().center());
        h.frames(2);
        let layout = h.layout();
        let window = floating_window(&layout, icon).unwrap_or_else(|| panic!("{icon}: the group floats"));
        assert_eq!(window_panels(window).len(), 3, "{icon}: the whole group floats");
        assert!(!window.column.iconic, "{icon}: the window is expanded");
        assert!(in_iconic_column(&layout, "swatches"), "{icon}: the icon column stays collapsed");
        for panel in tabs {
            let tab = h.tab(panel).unwrap_or_else(|| panic!("{icon}: the {panel} tab is drawn"));
            h.click(tab.center());
            h.frames(1);
            assert!(showing(&h.app.ui, panel), "{icon}: a click on the {panel} tab shows it");
        }
    }
}

#[test]
fn the_window_menu_opens_attributes_in_its_default_icon_group() {
    let mut h = Harness::new();
    h.app.run("window.panel", json!({"panel": "attributes"})).unwrap();
    assert_eq!(flyout_tab(&h.layout(), "appearance").as_deref(), Some("attributes"), "the command activates the requested tab");
    h.frames(2);
    let layout = h.layout();
    assert_eq!(flyout_tab(&layout, "appearance").as_deref(), Some("attributes"));
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("attributes"));
    assert!(floating_window(&layout, "attributes").is_none());
    h.app.run("window.panel", json!({"panel": "graphicStyles"})).unwrap();
    h.frames(2);
    assert_eq!(flyout_tab(&h.layout(), "appearance").as_deref(), Some("graphicStyles"));
    assert_eq!(h.app.ui.open_panel.as_deref(), Some("graphicStyles"));
    h.app.run("window.panel", json!({"panel": "graphicStyles"})).unwrap();
    h.frames(2);
    assert!(h.app.ui.open_panel.is_none(), "the same Window menu command still closes the flyout");
}

/// A click on a tab of an icon column's open flyout (Appearance's Graphic Styles) shows that panel: the flyout draws
/// the panel its open binding names, so the binding follows the pick.
#[test]
fn a_tab_picked_in_an_open_flyout_is_the_panel_it_draws() {
    for auto_collapse in [false, true] {
        let mut h = Harness::new();
        h.app.session.prefs.auto_collapse_icon_panels = auto_collapse;
        h.frames(2);
        h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
        h.frames(2);
        let tab = h.tab("graphicStyles").expect("the Graphic Styles tab is drawn");
        h.click(tab.center());
        h.frames(2);
        assert_eq!(flyout_tab(&h.layout(), "appearance").as_deref(), Some("graphicStyles"), "auto-collapse {auto_collapse}: in front");
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("graphicStyles"), "auto-collapse {auto_collapse}: drawn");
    }
}

/// "Opacity:" and "Characters" in the Appearance panel's flyout open their panel's popover and it stays open: the
/// flyout also draws its body in a pass that shows no rows, which must not put the popover away.
#[test]
fn the_appearance_flyout_links_keep_their_popover_open() {
    for (link, panel) in [("Opacity:", "transparency"), ("Characters", "character")] {
        let mut h = Harness::new();
        let text = h.app.run("text.create", json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].clone();
        h.app.run("select.set", json!({"ids": [text]})).unwrap();
        h.frames(2);
        h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
        h.frames(2);
        let at = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::Link && node.label() == Some(link))
            .find_map(|(_, node)| node.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .unwrap_or_else(|| panic!("{link} is drawn"));
        h.click(at);
        h.frames(5);
        assert_eq!(h.app.ui.transient_panel.as_deref(), Some(panel), "{link}: the popover stays open");
    }
}

/// Hiding the panels puts the Appearance flyout's popovers away: reopening it, as its shortcut does, with no press
/// that would dismiss one, must not draw them again.
#[test]
fn a_popover_does_not_come_back_when_the_hidden_appearance_flyout_shows_again() {
    use egui::accesskit::Role;
    for (role, label) in [(Role::Link, "Opacity:"), (Role::ColorWell, "Fill swatch")] {
        let mut h = Harness::new();
        h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 120, "height": 100})).unwrap();
        h.frames(2);
        h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
        h.frames(2);
        let at = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label() == Some(label))
            .find_map(|(_, node)| node.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .unwrap_or_else(|| panic!("{label} is drawn"));
        h.click(at);
        h.frames(3);
        let open = |h: &Harness| h.app.ui.appearance_panel.popup_row.is_some() || h.app.ui.appearance_panel.swatches_for.is_some();
        assert!(open(&h), "{label}: the popover is open");
        h.app.run("window.panels", json!({})).unwrap();
        h.frames(3);
        assert_eq!(h.app.ui.open_panel, None, "{label}: hiding the panels closes the flyout");
        h.app.run("window.panels", json!({})).unwrap();
        h.frames(2);
        h.app.run("window.panel", json!({"panel": "appearance"})).unwrap();
        h.frames(1);
        assert_eq!(h.app.ui.open_panel.as_deref(), Some("appearance"), "{label}: the flyout opens again");
        assert!(!open(&h), "{label}: without its popover");
    }
}

/// The Appearance body replays, without running, while the pointer is elsewhere: that is not the panel hidden, and
/// its popover is still open when the pointer comes back.
#[test]
fn a_popover_survives_the_pointer_leaving_the_appearance_flyout_and_returning() {
    use egui::accesskit::Role;
    for (role, label) in [(Role::Link, "Opacity:"), (Role::ColorWell, "Fill swatch")] {
        let mut h = Harness::new();
        h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 120, "height": 100})).unwrap();
        h.frames(2);
        h.click(h.icon("appearance").expect("the Appearance icon is drawn").center());
        h.frames(2);
        let at = h
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == role && node.label() == Some(label))
            .find_map(|(_, node)| node.bounds())
            .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
            .unwrap_or_else(|| panic!("{label} is drawn"));
        h.click(at);
        h.frames(3);
        let open = |h: &Harness| h.app.ui.appearance_panel.popup_row.is_some() || h.app.ui.appearance_panel.swatches_for.is_some();
        assert!(open(&h), "{label}: the popover is open");
        let away = h.canvas().center();
        h.frame(vec![Event::PointerMoved(away)]);
        h.frames(10);
        h.frame(vec![Event::PointerMoved(at)]);
        h.frames(3);
        assert!(open(&h), "{label}: still open");
    }
}

/// Right-click `panel`'s tab and return the label of each menu row drawn with the x of its first
/// glyph, on the screen and within the row's bounds.
fn tab_menu_texts(h: &mut Harness, panel: &str) -> Vec<(String, f32, f32)> {
    let tab = h.tab(panel).expect("the tab is drawn").center();
    let secondary = |pressed| Event::PointerButton { pos: tab, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(tab), secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frames(2);
    // Each menu row's label with the x of its first glyph, and that x within the row's bounds.
    let shown = crate::tests_labels::painted_shapes(&h.shapes)
        .into_iter()
        .filter_map(|(shape, transform, _)| {
            let egui::Shape::Text(t) = shape else { return None };
            let text = t.galley.text().to_string();
            let first = t.galley.rows.first().and_then(|r| Some(r.pos.x + r.row.glyphs.first()?.pos.x))?;
            let x = (transform * t.pos).x + first * transform.scaling;
            let row = h
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == egui::accesskit::Role::MenuItem && n.label() == Some(text.as_str()))
                .find_map(|(_, n)| n.bounds())?;
            Some((text, x, x - row.x0 as f32))
        })
        .collect();
    h.press(egui::Key::Escape, Default::default());
    shown
}

#[test]
fn a_tab_menus_stock_items_start_at_the_panel_items_check_column() {
    let mut h = Harness::new();
    let find = |shown: &[(String, f32, f32)], label: &str| {
        shown.iter().find(|(t, ..)| t == label).map(|(_, x, within)| (*x, *within)).unwrap_or_else(|| panic!("{label} missing from {shown:?}"))
    };
    let shown = tab_menu_texts(&mut h, "layers");
    let (panel_item, stock) = (find(&shown, "New Layer…"), find(&shown, "Float"));
    assert!((panel_item.0 - stock.0).abs() < 0.5, "\"Float\" starts at {}, the panel's \"New Layer…\" at {}", stock.0, panel_item.0);
    // With no document the Layers menu has no rows of its own, so nothing is indented for them.
    h.app.run("file.close", json!({})).unwrap();
    h.frame(vec![]);
    let shown = tab_menu_texts(&mut h, "layers");
    assert!(!shown.iter().any(|(t, ..)| t == "New Layer…"), "no Layers rows without a document");
    let within = find(&shown, "Float").1;
    assert!(within < stock.1 - 0.5, "\"Float\" starts {within} into its row with no rows before it, as far as {} after them", stock.1);
}

/// With Auto-Collapse Iconic Panels on, the popover the Gradient panel's stop chip opens from the panel's flyout leaves
/// the flyout open while it shows; once it closes, a click away from the flyout still closes it, and a press away from
/// both closes the popover and the flyout together.
#[test]
fn a_popover_opened_from_an_auto_collapsing_flyout_leaves_the_flyout_open() {
    let mut h = Harness::new();
    h.app.session.prefs.auto_collapse_icon_panels = true;
    h.app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 120, "height": 100})).unwrap();
    let stops = json!([{"offset": 0, "color": "#2468ac"}, {"offset": 1, "color": "#e09020"}]);
    h.app.run("paint.setFill", json!({"keepModel": true, "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    h.app.run("paint.setStroke", json!({"none": true, "focus": false})).unwrap();
    h.app.select_tool("directSelection");
    h.app.run("gradient.selectStop", json!({"index": 0})).unwrap();
    h.app.run("window.panel", json!({"panel": "gradient"})).unwrap();
    h.frames(3);
    let flyout = h.app.ui.open_panel.clone();
    assert!(flyout.is_some(), "the Gradient panel opens in its icon column's flyout");
    let popover = craft::ui::dialog::dialog_id(crate::dialogs::gradient_stop::KIND);
    let popover_open = |h: &Harness| h.app.dialogs().unwrap().with(|host| host.stack().contains(popover));
    let chip = h
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some("Edit the stop"))
        .find_map(|(_, node)| node.bounds())
        .map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))
        .expect("the flyout's stop chip");
    h.click(chip.center());
    h.frames(3);
    assert!(popover_open(&h), "the chip opens the stop popover");
    assert_eq!(h.app.ui.open_panel, flyout, "the flyout stays open while its panel's popover shows");
    h.press(egui::Key::Escape, Default::default());
    h.frames(2);
    assert!(!popover_open(&h), "Escape closes the popover");
    assert_eq!(h.app.ui.open_panel, flyout, "closing the popover leaves the flyout open");
    h.click(h.canvas().center());
    assert_eq!(h.app.ui.open_panel, None, "a click away from the flyout still closes it");

    // With the popover open again, one press away from both closes the popover and the flyout.
    h.app.run("window.panel", json!({"panel": "gradient"})).unwrap();
    h.frames(3);
    assert_eq!(h.app.ui.open_panel, flyout, "the flyout opens again");
    h.click(chip.center());
    h.frames(3);
    assert!(popover_open(&h), "the chip opens the stop popover again");
    assert_eq!(h.app.ui.open_panel, flyout, "the flyout stays open while the popover shows");
    h.click(h.canvas().center());
    h.frames(2);
    assert!(!popover_open(&h), "a press away closes the popover");
    assert_eq!(h.app.ui.open_panel, None, "and the flyout with it");
}

/// In an icon-column flyout short of room, a tab whose name does not fit ends its name in an ellipsis inside the tab,
/// and hovering it shows the whole name.
#[test]
fn a_cut_flyout_tab_name_ends_in_an_ellipsis_and_shows_whole_on_hover() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    const NAME: &str = "Transform";
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    // A fourth tab leaves the Transform, Align and Pathfinder flyout short of room.
    app.run("window.panel.dock", json!({"panel": "navigator", "onto": "align"})).unwrap();
    let mut window = Panel::new(app, |app, ui| app.ui(ui));
    window.room(SCREEN.size());
    window.app().ui.open_panel = Some("align".to_owned());
    for _ in 0..3 {
        window.frame();
    }
    let tab = window.rect_role(NAME, Role::TAB);
    let (shapes, _) = window.paint_at(1.0);
    let shown: Vec<String> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if tab.expand(0.5).contains_rect(text.visual_bounding_rect()) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(
        shown.iter().any(|text| text.strip_suffix('\u{2026}').is_some_and(|kept| !kept.is_empty() && NAME.starts_with(kept))),
        "the {NAME} tab {tab:?} shows the start of its name and an ellipsis: {shown:?}"
    );
    let before = window.painted(NAME).len();
    window.frame_with(vec![Event::PointerMoved(tab.center())]);
    window.advance(craft::ui::contract::tooltip::DELAY);
    window.frame();
    window.frame();
    let after = window.painted(NAME);
    assert_eq!(after.len(), before + 1, "hovering the tab shows its whole name once more: {after:?}");
}

/// A Stroke link click in a pass egui discards still opens Stroke Options. The click is not
/// replayed, so the rerun reads the open state saved on the discarded pass; the save runs on
/// every pass. A closed popover's body still runs through its exit fade, so the last check is
/// made a second later, after any fade has ended.
#[test]
fn a_discarded_stroke_link_click_opens_stroke_options() {
    for (control_bar, label) in [(true, "Stroke:"), (false, "Stroke")] {
        let mut h = Harness::new();
        h.app.ui.control_bar = control_bar;
        h.app.run("shape.line", json!({"x1": 50, "y1": 50, "x2": 200, "y2": 120})).unwrap();
        h.app.select_tool("selection");
        h.frames(3);
        let link = h
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::accesskit::Role::Link && n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label} link is shown"));
        let pos = pos2(((link.x0 + link.x1) / 2.0) as f32, ((link.y0 + link.y1) / 2.0) as f32);
        let has_stroke_options = |h: &Harness| h.nodes.iter().any(|(_, n)| n.label() == Some("Stroke Options"));
        let passes = h.click_in_discarded_pass(pos);
        assert!(passes > 1, "{label}: the click's pass was discarded and run again");
        assert!(has_stroke_options(&h), "{label}: Stroke Options opens after the discarded click");
        h.time += 1.0;
        h.frames(2);
        assert!(has_stroke_options(&h), "{label}: Stroke Options is still open once any exit fade has ended");
    }
}

/// The expanded icon column in a 790 pt cell keeps each list panel's group at least the list panels' least height
/// below its tab strip. The dock stacks a column's groups in its cell, or, where their least heights need more, in a
/// body as tall as those heights that scrolls in the cell.
#[test]
fn the_expanded_icon_column_keeps_room_for_each_list_panel() {
    use craft::ui::docking::{ColumnBar, group_rects, stacked_height};
    let app = VectorcraftApp::new(Session::new(), Default::default());
    let specs = Specs::of(&app, false);
    let spec = |panel: &String| specs.spec(panel);
    let groups = crate::state::ICON_PANEL_GROUPS.iter().map(|group| Group::new(group.iter().map(|panel| (*panel).to_owned()).collect(), 0));
    let column = Column::new(groups.collect());
    let sizes = DockSizes::of(&egui::Context::default());
    let cell = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 790.0));
    let room = cell.with_max_y(cell.max.y.max(stacked_height(&column, &spec, &sizes) + sizes.bar));
    for (group, rect) in column.groups.iter().zip(group_rects(&column, &spec, room, ColumnBar::Own, &sizes)) {
        if group.panels.iter().any(|panel| LIST_PANELS.contains(&panel.as_str())) {
            let body = rect.height() - sizes.strip;
            assert!(body >= LIST_PANEL_MIN_HEIGHT - 0.5, "{:?} keeps {body} pt below its tabs, under {LIST_PANEL_MIN_HEIGHT} pt", group.panels);
        }
        if group.panels.iter().any(|panel| panel == "glyphs") {
            let body = rect.height() - sizes.strip;
            assert!(body >= GLYPHS_MIN_HEIGHT - 0.5, "the Glyphs group keeps {body} pt below its tabs");
        }
    }
    // A panel outside the list groups still fits a shorter cell.
    let compact = Column::new(vec![Group::new(vec!["transform".to_owned()], 0)]);
    let cell = Rect::from_min_size(Pos2::ZERO, vec2(300.0, LIST_PANEL_MIN_HEIGHT / 2.0));
    let room = cell.with_max_y(cell.max.y.max(stacked_height(&compact, &spec, &sizes) + sizes.bar));
    let rect = group_rects(&compact, &spec, room, ColumnBar::Own, &sizes).into_iter().next().unwrap();
    assert!(rect.height() - sizes.strip < LIST_PANEL_MIN_HEIGHT, "a non-list panel can keep its compact body");
}

#[test]
fn the_glyphs_flyout_has_room_for_the_grid() {
    let mut h = Harness::new();
    h.app.run("text.create", json!({"x": 10, "y": 40, "text": "A", "font": "Source Sans 3"})).unwrap();
    h.app.ui.open_panel = Some("glyphs".into());
    h.frames(8);
    let grid = h.named("Glyphs", egui::accesskit::Role::ListBox).expect("the glyph grid is shown");
    assert!(grid.height() >= 32.0, "the glyph grid has at least a row of space: {grid:?}");
}

thread_local! {
    /// How many times this thread built a panel's menu rows and ran a group's header.
    static DOCK_RUNS: std::cell::Cell<[u64; 2]> = const { std::cell::Cell::new([0; 2]) };
}

fn count_dock_run(at: usize) {
    DOCK_RUNS.with(|runs| {
        let mut now = runs.get();
        if let Some(n) = now.get_mut(at) {
            *n += 1;
        }
        runs.set(now);
    });
}

pub(super) fn count_panel_rows() {
    count_dock_run(0);
}

pub(super) fn count_group_header() {
    count_dock_run(1);
}

/// The menu rows built and the group headers run on this thread so far.
fn dock_runs() -> [u64; 2] {
    DOCK_RUNS.with(std::cell::Cell::get)
}

/// What `frames` runs of the docked columns: the menu rows built and the group headers run.
fn dock_runs_in(h: &mut Harness, frames: impl FnOnce(&mut Harness)) -> [u64; 2] {
    let before = dock_runs();
    frames(h);
    let after = dock_runs();
    [after[0] - before[0], after[1] - before[1]]
}

/// A window with the default workspace after the installed fonts' scan and its first frames, with nothing left to
/// settle. While it lasts, no other test's plug-in or font runs the docked columns ([`crate::testing::steady_inputs`]).
fn settled() -> Harness {
    let mut h = Harness::new();
    h._steady = Some(crate::testing::steady_inputs());
    h.frames(10);
    h
}

/// How each docked column took part in the last pass: whether it ran, for each column shown as a memoized view.
fn column_runs(h: &Harness) -> Vec<bool> {
    use craft::ui::testing::{MemoRun, last_pass_memo_runs};
    last_pass_memo_runs(&h.ctx).into_iter().filter(|(name, _, _)| name.contains("ColumnView<")).map(|(_, _, run)| run == MemoRun::Ran).collect()
}

/// While no panel changes, idle passes and pointer moves over the canvas replay the Tools column, the Properties column
/// and the closed icon column: none runs, the group's header does not run and the panel's menu rows are not built.
#[test]
fn idle_passes_and_canvas_moves_replay_the_docked_columns() {
    let mut h = settled();
    assert_eq!(dock_runs_in(&mut h, |h| h.frames(10)), [0, 0], "idle passes replay the docked columns");
    assert_eq!(column_runs(&h), [false; 3], "the Tools, Properties and icon columns replay in an idle pass");
    let canvas = h.canvas();
    let moves = dock_runs_in(&mut h, |h| {
        for k in 0..10 {
            h.frame(vec![Event::PointerMoved(canvas.center() + vec2(k as f32 * 7.0, k as f32 * 3.0))]);
            assert_eq!(column_runs(h), [false; 3], "move {k} over the canvas replays the three docked columns");
        }
    });
    assert_eq!(moves, [0, 0], "pointer moves over the canvas replay the docked columns");
}

/// A change made with no input at the dock still shows in the next pass: a command that draws and selects a
/// rectangle runs the Properties column, which shows the rectangle's width. A click in the dock runs the column in the
/// passes of its press and release and in the pass after, and the column replays again after that.
#[test]
fn a_change_without_input_runs_the_columns_that_show_it() {
    let mut h = settled();
    h.app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 137, "height": 41})).unwrap();
    let edit = dock_runs_in(&mut h, |h| h.frames(1));
    assert!(edit[1] > 0, "the edit runs the Properties column's header: {edit:?}");
    assert!(painted_text(&h, |t| t.starts_with("137")).is_some(), "the Properties panel shows the new rectangle's width");
    h.frames(10);
    let tab = h.tab("properties").expect("the Properties tab is drawn");
    let click = dock_runs_in(&mut h, |h| h.click(tab.center()));
    assert!(click[1] >= 3, "the press, the release and the pass after run the column: {click:?}");
    let canvas = h.canvas().center();
    h.frame(vec![Event::PointerMoved(canvas)]);
    h.frames(2);
    assert_eq!(dock_runs_in(&mut h, |h| h.frames(5)), [0, 0], "the column replays again once the click is over");
}

/// A replayed column paints the text and places of the last pass that ran it: the docked columns beside the canvas
/// show what they showed. The bars above and below them are not in the columns.
#[test]
fn a_replayed_docked_column_paints_what_its_last_run_painted() {
    let mut h = settled();
    h.app.run("shape.rectangle", json!({"x": 20, "y": 30, "width": 137, "height": 41})).unwrap();
    let texts = |h: &Harness| {
        let canvas = h.canvas();
        crate::tests_labels::painted_shapes(&h.shapes)
            .into_iter()
            .filter_map(|(shape, transform, _)| match shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), transform * t.galley.rect.translate(t.pos.to_vec2()))),
                _ => None,
            })
            .filter(|(_, rect)| {
                let beside = rect.min.x >= canvas.right() || rect.max.x <= canvas.left();
                beside && rect.min.y >= canvas.top() && rect.max.y <= canvas.bottom()
            })
            .collect::<Vec<_>>()
    };
    // The frames that follow the edit run the columns until what they show settles.
    let mut ran = None;
    for _ in 0..20 {
        if dock_runs_in(&mut h, |h| h.frames(1)) != [0, 0] {
            ran = Some(texts(&h));
        }
    }
    let ran = ran.expect("the edit ran the docked columns");
    assert!(ran.iter().any(|(text, _)| text.starts_with("137")), "the run shows the rectangle's width");
    for _ in 0..3 {
        assert_eq!(dock_runs_in(&mut h, |h| h.frames(1)), [0, 0], "the pass replays the docked columns");
        assert_eq!(texts(&h), ran, "the replayed columns paint the text of their last run, in the same places");
    }
}

/// A right click on an icon of the closed icon column opens the icon's menu in the passes after it, with no further
/// input, while the column otherwise replays.
#[test]
fn a_right_click_on_a_replayed_icon_column_opens_the_icon_menu() {
    let mut h = settled();
    h.frames(5);
    assert_eq!(column_runs(&h), [false; 3], "the three docked columns replay before the click");
    let icon = h.icon("color").expect("the Color icon is drawn").center();
    let secondary = |pressed| Event::PointerButton { pos: icon, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    h.frame(vec![Event::PointerMoved(icon), secondary(true)]);
    h.frame(vec![secondary(false)]);
    h.frames(2);
    let rows = h.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::MenuItem).count();
    assert!(rows > 0, "the icon's menu is open");
}

/// While the Properties column replays, it still asks for a pass at the Recently Added font list's recheck time. When
/// that time passes and no shown body reads the list again, the column runs once and then replays again.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_passed_recently_added_deadline_runs_the_column_once() {
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    let mut h = settled();
    let now = SystemTime::now();
    let generation = vectorcraft_text::FontDb::global().generation();
    h.app.ui.font_filters.sets.push("recently-added".into());
    h.app.canvas.recently_added = Some((generation, now, Arc::from(vec!["Test Family".into()]), Some(now + Duration::from_secs(1234))));
    h.frames(10);
    assert_eq!(dock_runs_in(&mut h, |h| h.frames(5)), [0, 0], "the column replays before the recheck time");
    // The replayed column still asks for a pass at the recheck time.
    let before = dock_runs();
    h.time += 0.05;
    let input = egui::RawInput { time: Some(h.time), screen_rect: Some(h.screen), ..Default::default() };
    let out = crate::testing::app_frame(&mut h.app, &h.ctx, input);
    assert_eq!(dock_runs(), before, "the frame replays the column");
    let delay = out.viewport_output[&ViewportId::ROOT].repaint_delay;
    // An idle frame with nothing due asks for no pass (`Duration::MAX`). The time left only shrinks while the test runs.
    assert!(delay <= Duration::from_secs(1234), "a pass is asked for by the recheck time: {delay:?}");
    // The clock passes the same recheck time: the time is in the column's version too, so a changed one would run it.
    crate::font_menu::ADDED_CLOCK_AHEAD.set(Duration::from_secs(1235));
    let passed = dock_runs_in(&mut h, |h| h.frames(1));
    assert!(passed[1] > 0, "the passed recheck time runs the Properties column: {passed:?}");
    assert_eq!(dock_runs_in(&mut h, |h| h.frames(5)), [0, 0], "the column replays again after that run");
}

/// How many times `frames` runs the body of the Properties panel, the panel in front of the default workspace.
fn properties_runs_in(h: &mut Harness, frames: impl FnOnce(&mut Harness)) -> u64 {
    let before = crate::dock::tests::runs();
    frames(h);
    crate::dock::tests::runs() - before
}

/// Text typed on the canvas runs the docked Properties panel once for each character, in the frame that shows it: the
/// frame after it replays the body.
#[test]
fn a_character_typed_on_the_canvas_runs_the_docked_properties_panel_once() {
    let mut h = settled();
    let text = h.app.run("text.create", json!({"x": 100, "y": 140, "text": "HHHH", "size": 36})).unwrap();
    let text = text["id"].as_u64().expect("text.create answers the new type's id");
    h.app.run("select.set", json!({"ids": [text]})).unwrap();
    h.app.select_tool("type");
    h.app.session.set_tool_option("textSelection", &json!({"editing": text, "anchor": 4, "caret": 4}));
    h.frames(12);
    // The first character also publishes the states the menus have while typing.
    h.frame(vec![Event::Text("x".into())]);
    h.frames(5);
    let (mut on_keys, mut after_keys) = (0, 0);
    for _ in 0..20 {
        on_keys += properties_runs_in(&mut h, |h| h.frame(vec![Event::Text("x".into())]));
        after_keys += properties_runs_in(&mut h, |h| h.frames(1));
    }
    let typed = match &h.app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(text)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    assert_eq!(typed, format!("HHHH{}", "x".repeat(21)), "the canvas took the keys");
    assert!(on_keys >= 20, "each character runs the Properties body: {on_keys}");
    assert_eq!(after_keys, 0, "the frames after a character replay it");
}
