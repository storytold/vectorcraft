//! The dock area as the user sees it: whole-window frames driven by pointer and key events.

use egui::{Event, PointerButton, Pos2, Rect, ViewportId, pos2, vec2};
use vectorcraft_engine::Session;

use craft::ui::runtime::frame::{ChromeToggle, request_chrome_toggle};

use super::*;

mod appearance_flyout;
mod bar_popovers;
mod color_flyout;
mod control_bar_place;
mod font_menu;
mod layers_keys;
mod layers_locate;
mod properties_popovers;
mod slim_strip;
mod stop_popover;
mod tool_options;
mod tool_rail;

include!("../tests/support/panel_docking/tests.rs");

impl Harness {
    /// Hides the panels the way Tab (`Panels`) or Shift+Tab (`PanelsKeepTools`) does.
    fn hide_panels(&mut self, toggle: ChromeToggle) {
        request_chrome_toggle(&self.ctx, ViewportId::ROOT, toggle);
        self.frames(2);
        assert!(!panels_shown(&self.app), "the panels are hidden");
    }
}

/// Both Tools widths use the same full-height square frame as the icon rail.
#[test]
fn docked_tools_share_the_icon_rails_flush_frame() {
    use egui::emath::GuiRounding as _;

    let mut h = Harness::new();
    let [single, double] = [false, true].map(|double| {
        h.app.run("window.toolbarColumns", json!({ "double": double })).unwrap();
        h.frames(3);
        h.time += 0.05;
        let input = egui::RawInput { time: Some(h.time), screen_rect: Some(SCREEN), ..Default::default() };
        let out = crate::testing::app_frame(&mut h.app, &h.ctx, input);
        let area = h.app.dock_rt.space.as_ref().expect("dock area").area;
        let columns = &h.app.dock_rt.columns;
        let tools = columns.iter().find(|(panel, _)| panel == crate::toolbar::TOOLS).expect("Tools column").1;
        let icons = columns.iter().find(|(panel, _)| panel == "color").expect("icon column").1;
        assert_eq!(tools.min, area.min, "Tools begins at the dock's outer corner");
        assert_eq!(tools.right(), h.canvas().left(), "the canvas begins at the Tools edge");
        assert_eq!(tools.bottom(), area.bottom(), "Tools extends to the bottom chrome");
        assert!(area.bottom() < SCREEN.bottom(), "bottom chrome is visible");
        let frame = |bounds: Rect| {
            let bounds = bounds.round_to_pixels(h.ctx.pixels_per_point());
            crate::tests_labels::flat_painted_shapes(&out.shapes)
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect == bounds
                            && rect.stroke.width > 0.0
                            && rect.corner_radius == egui::CornerRadius::ZERO
                            && rect.stroke_kind == egui::StrokeKind::Inside =>
                    {
                        Some(rect.stroke)
                    }
                    _ => None,
                })
                .expect("full square column outline")
        };
        assert_eq!(frame(tools), frame(icons));
        tools.width()
    });
    assert!(double > single, "two columns widen the Tools rail");
}

fn main_panels(layout: &Layout<String>) -> Vec<String> {
    dock_columns(layout).first().map(|c| c.groups.iter().flat_map(|g| g.panels.clone()).collect()).unwrap_or_default()
}

/// The columns of the dock at the window's end edge, from the edge inwards.
fn end_columns(layout: &Layout<String>) -> &[Column<String>] {
    edge_columns(layout, DockEdge::End)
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

/// A layout saved while a panel this version does not have (one that was removed, or one of a later version) was closed
/// together with Layers: Layers reopens without it, from the Window menu and with the panel shortcut, which reopens the
/// tabs it hid.
#[test]
fn a_tab_closed_together_with_an_unknown_panel_reopens_without_it() {
    for removed in ["generateImage", "ofALaterVersion"] {
        let mut h = Harness::new();
        // Which column Layers is in.
        let column = |h: &Harness| column_panels(&h.layout()).iter().position(|panels| panels.contains(&"layers".to_string()));
        let before = column(&h);
        hide_group(&mut h.app, "layers").unwrap();
        let hidden = &h.app.ui.docking_hidden_groups;
        assert!(hidden[0].contains(&"libraries".to_string()), "{hidden:?}");
        // The removed panel stands where Libraries was.
        let mut saved = serde_json::to_value(&h.app.ui).unwrap();
        for key in ["dock", "docking_hidden_groups"] {
            let text = saved[key].to_string().replace("\"libraries\"", &format!("\"{removed}\""));
            assert!(text.contains(removed), "{key}");
            saved[key] = serde_json::from_str(&text).unwrap();
        }
        let load = || serde_json::from_value::<UiState>(saved.clone()).unwrap().sanitized();
        for with_shortcut in [false, true] {
            h.app.ui = load();
            let hidden = inspect(&h.app, &h.ctx)["hidden"].clone();
            let hidden = hidden.as_array().unwrap();
            assert!(hidden.contains(&json!("layers")) && !hidden.contains(&json!(removed)), "{hidden:?}");
            if with_shortcut {
                restore_hidden_group(&mut h.app, "layers").unwrap();
            } else {
                h.app.run("window.panel", json!({"panel": "layers"})).unwrap();
            }
            let layout = h.layout();
            assert!(layout.contains(&"layers".to_string()), "{removed}, shortcut {with_shortcut}");
            assert_eq!(column(&h), before, "{removed}, shortcut {with_shortcut}: back in its column");
            assert!(!layout.contains(&removed.to_string()), "{removed}, shortcut {with_shortcut}");
        }
    }
}

/// A hidden tab reopens without a deleted toolbar, including when its shortcut restores the group.
#[test]
fn a_hidden_tab_reopens_without_a_deleted_toolbar() {
    let mut h = Harness::new();
    let [tab, rail] = ["layers", "toolbar:99"].map(str::to_owned);
    let mut layout = h.layout();
    layout.apply(Action::float(rail.clone(), Rect::from_min_size(pos2(200.0, 100.0), vec2(60.0, 200.0)))).unwrap();
    h.set_layout(layout);
    apply(&mut h.app, None, vec![Action::close(tab.clone()), Action::close(rail.clone())]).unwrap();
    let ws = &h.app.ui.dock_workspace;
    let mut hidden = ws.hidden().to_vec();
    for (_, place) in hidden.iter_mut().filter(|(id, _)| id == &tab || id == &rail) {
        place.closed_with = vec![tab.clone(), rail.clone()];
    }
    h.app.ui.dock_workspace = Arc::new(Workspace::from_parts(ws.layout().clone(), hidden, ws.floated().to_vec()));

    reconcile_switched_with(&mut h.app, false);
    let reconciled = Arc::clone(&h.app.ui.dock_workspace);
    h.app.run("window.panel", json!({"panel": tab})).unwrap();
    assert!(h.layout().contains(&tab));
    assert!(h.hidden(&rail));

    h.app.ui.dock_workspace = reconciled;
    h.app.ui.docking_hidden_groups = vec![vec![tab.clone(), rail.clone()]];
    restore_hidden_group(&mut h.app, &tab).unwrap();
    assert!(h.layout().contains(&tab));
    assert!(h.hidden(&rail));
}

/// Loading a layout closes the panels of a toolbar that is gone. A group torn off the Tools panel stays, since the
/// plug-in whose tool leads it loads later: after a workspace switch it stays while plug-ins load, and closes once they
/// have loaded without its tool.
#[test]
fn fitting_a_layout_closes_gone_toolbars_and_waits_for_plugin_tools() {
    let [bar, bar_strip, plugin_strip] = ["toolbar:99", "strip:99:pen", "strip:tools:plugin.test.ui.docking.absent"].map(str::to_owned);
    let panels = [&bar, &bar_strip, &plugin_strip];
    // A layout of its own for each case: the panels one case closed stay recorded as closed.
    let opened = || {
        let mut h = Harness::new();
        let mut layout = h.layout();
        for (i, panel) in panels.into_iter().enumerate() {
            let at = pos2(200.0 + 80.0 * i as f32, 100.0);
            layout.apply(Action::float(panel.clone(), Rect::from_min_size(at, vec2(60.0, 200.0)))).unwrap();
        }
        h.set_layout(layout);
        h
    };
    let open = |h: &Harness| panels.map(|panel| h.layout().contains(panel));

    let mut h = opened();
    h.app.ui = std::mem::take(&mut h.app.ui).sanitized();
    assert_eq!(open(&h), [false, false, true], "loaded");

    let mut h = opened();
    assert_eq!(open(&h), [true, true, true]);
    reconcile_switched_with(&mut h.app, true);
    assert_eq!(open(&h), [false, false, true], "switched while plug-ins load");
    // No plug-in loads in this session, so the next frame finds them loaded.
    let ctx = h.ctx.clone();
    h.app.tick(&ctx);
    assert_eq!(open(&h), [false, false, false], "the plug-ins have loaded");
    let mut expected = Harness::new();
    crate::toolbar::announce_closed_strips(&mut expected.app, 1);
    assert_eq!(h.app.ui.status, expected.app.ui.status);
    let hidden = inspect(&h.app, &h.ctx)["hidden"].clone();
    assert_eq!(panels.map(|panel| hidden.as_array().unwrap().contains(&json!(panel))), [false; 3], "{hidden}");

    let mut h = opened();
    assert_eq!(reconcile_switched_with(&mut h.app, false), 2);
    assert_eq!(open(&h), [false, false, false], "switched after plug-ins loaded");
    assert_eq!(reconcile_switched_with(&mut h.app, false), 0);
}

/// Reset keeps strips open while plug-ins load, then closes the strip whose tool is still missing. The installed
/// plug-ins are the whole process's, so the test runs in its own.
#[test]
fn reset_waits_for_a_strip_tool_loading_in_the_background() {
    if !crate::testing::in_own_process("panel_docking::tests::reset_waits_for_a_strip_tool_loading_in_the_background") {
        return;
    }
    let mut h = Harness::new();
    let id = "test.ui.docking.striploading";
    let tool = vectorcraft_tools::plugin_tool::tool_id(id);
    let missing = vectorcraft_tools::plugin_tool::tool_id("test.ui.docking.stripmissing");
    h.app.run("window.toolbar.new", json!({"name": "Drawing Tools"})).unwrap();
    let bar = crate::custom_toolbars::find_mut(&mut h.app.ui, "Drawing Tools").unwrap();
    bar.slots = vec![vec![tool.to_owned(), "pen".to_owned()]];
    let owner = crate::toolbar::Owner::Toolbar(bar.id);
    let strips = [tool, missing].map(|first| crate::toolbar::strip_id(&owner, first));
    let mut layout = h.layout();
    for (strip, x) in strips.iter().zip([200.0, 280.0]) {
        layout.apply(Action::float(strip.clone(), Rect::from_min_size(pos2(x, 100.0), vec2(60.0, 200.0)))).unwrap();
    }
    h.set_layout(layout);
    crate::workspaces::save_as(&mut h.app.ui, "Drawing").unwrap();

    let dir = std::env::temp_dir().join(format!("vectorcraft-ui-strip-loading-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let grant = json!(["ui.tool"]);
    let manifest = json!({"id": id, "name": "Strip Tool", "version": "1", "api": 8, "kind": "tool", "toolGroup": "rectangle", "permissions": grant});
    let module = wat::parse_str(vectorcraft_plugins::wat::tool(&manifest.to_string(), &[("down", "{}")])).unwrap();
    // Install once to store the module and its grant. The test session loads it from disk.
    vectorcraft_engine::store::grant_keys::keep_grant_keys_in_memory();
    let mut installer = Session::new();
    installer.attach_plugin_store(dir.clone());
    installer.allow_plugin_grants_from_requests();
    installer.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&module), "grant": grant})).unwrap();
    vectorcraft_plugins::registry::remove(id);

    let open = |h: &Harness| strips.each_ref().map(|strip| layout_of(&h.app.ui).contains(strip));
    h.app.session.load_plugins_in_background(true);
    h.app.session.attach_plugin_store(dir.clone());
    let loading = h.app.session.plugins_loading();
    let tool_before = vectorcraft_tools::tool_info(tool).is_some();
    crate::workspaces::reset(&mut h.app);
    let after_reset = open(&h);
    check_switched_strips(&mut h.app);
    let while_loading = open(&h);
    let still_loading = h.app.session.plugins_loading();
    h.app.session.finish_plugin_loads();
    let tool_after = vectorcraft_tools::tool_info(tool).is_some();
    check_switched_strips(&mut h.app);
    let after_load = open(&h);
    vectorcraft_plugins::registry::remove(id);
    vectorcraft_plugins::registry::revoke(id);
    vectorcraft_plugins::registry::set_storage(id, None);
    std::fs::remove_dir_all(&dir).unwrap();

    assert!(loading);
    assert!(!tool_before);
    assert_eq!(after_reset, [true, true]);
    assert!(still_loading);
    assert_eq!(while_loading, [true, true]);
    assert!(tool_after);
    assert_eq!(after_load, [true, false]);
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

/// A command that would open a panel with no content is an error and leaves the layout as it was: an id the app does not
/// know, a toolbar or torn-off tool group that is gone, and a panel plug-in that is not installed. Every action that can
/// open a panel is refused, and so are the other docking commands.
#[test]
fn a_command_does_not_open_a_panel_without_content() {
    let mut h = Harness::new();
    let before = h.layout();
    let rect = Rect::from_min_size(pos2(200.0, 100.0), vec2(260.0, 300.0));
    for (panel, error) in [
        ("nope", "unknown panel `nope`"),
        ("toolbar:99", "unknown panel `toolbar:99`"),
        ("strip:99:pen", "unknown panel `strip:99:pen`"),
        ("strip:tools:nope", "unknown panel `strip:tools:nope`"),
        ("plugin:test.ui.missing", "no plug-in `test.ui.missing` (see plugin.list)"),
    ] {
        let id = || panel.to_owned();
        for action in [
            Action::open(id(), None),
            Action::open(id(), Some("layers".to_owned())),
            Action::open_at(id(), "layers".to_owned(), DockPlacement::tab(None)),
            Action::float(id(), rect),
        ] {
            for command in ["window.panel.layout", "ui.dock"] {
                assert_eq!(h.app.run(command, json!({"action": action})).unwrap_err(), error, "{command} {action:?}");
                assert_eq!(h.layout(), before, "{command} {action:?} changed nothing");
            }
        }
        for command in ["window.panel.activate", "window.panel.float", "window.panel.dock", "window.panel.move"] {
            let refused = h.app.run(command, json!({"panel": panel, "anchor": "layers"})).unwrap_err();
            let error = if panel == "nope" { "panel must name a registered panel" } else { error };
            assert_eq!(refused, error, "{command} {panel}");
            assert_eq!(h.layout(), before, "{command} {panel} changed nothing");
        }
    }
}

/// A panel that the layout holds is not opened by a command, so one whose toolbar has gone still floats and closes.
#[test]
fn a_panel_without_content_that_is_open_still_floats_and_closes() {
    let gone = "toolbar:99".to_owned();
    let mut h = Harness::new();
    let mut layout = h.layout();
    layout.apply(Action::float(gone.clone(), Rect::from_min_size(pos2(200.0, 100.0), vec2(260.0, 300.0)))).unwrap();
    h.set_layout(layout);
    let moved = Rect::from_min_size(pos2(400.0, 300.0), vec2(260.0, 300.0));
    h.app.run("window.panel.layout", json!({"action": Action::float(gone.clone(), moved)})).unwrap();
    assert_eq!(floating_window(&h.layout(), &gone).map(|window| window.rect.min), Some(moved.min));
    h.app.run("window.panel.close", json!({"panel": gone})).unwrap();
    assert!(!h.layout().contains(&gone));
}

/// `ui.dock`'s `move` refuses a `zone` that is not a string and leaves the layout as it was; without one the panel joins
/// the target's group.
#[test]
fn ui_dock_refuses_a_zone_that_is_not_a_string() {
    let mut h = Harness::new();
    let before = h.layout();
    let to = |zone: Value| json!({"operation": "move", "panel": "swatches", "target": "layers", "zone": zone});
    assert_eq!(h.app.run("ui.dock", to(json!(42))).unwrap_err(), "zone must be a string, not `42`");
    assert_eq!(h.layout(), before);
    h.app.run("ui.dock", to(Value::Null)).unwrap();
    assert!(mates(&h.layout(), "layers").contains(&"swatches".to_owned()));
}

/// Floating dock operations reject a rect whose width overflows `f32`.
#[test]
fn ui_dock_refuses_a_rect_with_an_overflowing_width() {
    let mut h = Harness::new();
    for operation in ["float", "moveFloating"] {
        if operation == "moveFloating" {
            h.app.run("window.panel.float", json!({"panel": "swatches"})).unwrap();
        }
        let before = h.layout();
        let params = json!({"operation": operation, "panel": "swatches", "rect": [200.0, 100.0, 1e40, 300.0]});
        let error = h.app.run("ui.dock", params).unwrap_err();
        assert!(error.contains("rect"), "{operation}: {error}");
        assert_eq!(h.layout(), before, "{operation}");
    }
}

/// An uppercase center zone honors the requested tab order.
#[test]
fn ui_dock_moves_before_a_tab_with_an_uppercase_center_zone() {
    let mut h = Harness::new();
    h.app.run("window.panel.move", json!({"panel": "stroke", "anchor": "layers"})).unwrap();
    let params = json!({"operation": "move", "panel": "swatches", "target": "stroke", "zone": "CENTER", "before": "layers"});
    h.app.run("ui.dock", params).unwrap();
    assert!(mates(&h.layout(), "stroke").windows(2).any(|tabs| tabs == ["swatches", "layers"]));
}

/// A center move with a null `before` puts the panel where the move without `before` puts it.
#[test]
fn ui_dock_treats_a_null_before_as_omitted_for_center_moves() {
    let mut omitted = Harness::new();
    let mut explicit_null = Harness::new();
    let mut params = json!({"operation": "move", "panel": "swatches", "target": "layers", "zone": "center"});
    omitted.app.run("ui.dock", params.clone()).unwrap();
    params["before"] = Value::Null;
    explicit_null.app.run("ui.dock", params).unwrap();
    assert_eq!(explicit_null.layout(), omitted.layout());
}

/// A custom toolbar strip cannot reopen after its group shrinks to one tool.
#[test]
fn window_panel_float_refuses_a_custom_toolbar_strip_with_one_tool() {
    let mut h = Harness::new();
    h.app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    h.app.run("toolbar.addTool", json!({"tool": "artboard", "toolbar": "Mine"})).unwrap();
    h.app.run("toolbar.addTool", json!({"tool": "slice", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
    let owner = Owner::Toolbar(crate::custom_toolbars::find(&h.app.ui, "Mine").expect("the toolbar Mine").id);
    let strip = crate::toolbar::strip_id(&owner, "artboard");
    h.app.run("window.floatTools", json!({"tool": "artboard", "floating": true, "toolbar": "Mine"})).unwrap();
    assert!(h.layout().contains(&strip));
    h.app.run("toolbar.removeTool", json!({"tool": "slice", "toolbar": "Mine"})).unwrap();

    let before = h.layout();
    assert!(!before.contains(&strip));
    assert_eq!(h.app.run("window.panel.float", json!({"panel": strip})).unwrap_err(), format!("unknown panel `{strip}`"));
    assert_eq!(h.layout(), before);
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

/// The opaque rects the last frame painted inside `cell`, each cut to the part its clip shows.
fn opaque_rects_in(shapes: &[egui::epaint::ClippedShape], cell: Rect) -> Vec<egui::epaint::RectShape> {
    crate::tests_labels::painted_shapes(shapes)
        .into_iter()
        .filter_map(|(shape, transform, clip)| match shape {
            egui::Shape::Rect(r) if r.fill.a() == 255 => {
                let mut r = r.clone();
                r.rect = (transform * r.rect).intersect(clip);
                (r.rect.is_positive() && cell.expand(0.75).contains_rect(r.rect)).then_some(r)
            }
            _ => None,
        })
        .collect()
}

/// The docked Tools column with no document open, in each color scheme and at UI Scaling 100% and 200%: its bar and its
/// body are square and fill the column from the dock's outer corner, so it does not look like a floating window.
#[test]
fn the_docked_tools_column_is_square_and_flush_with_no_document_open() {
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
            let area = app.dock_rt.space.as_ref().unwrap_or_else(|| panic!("{case}: the dock is laid out")).area;
            assert_eq!(cell.min, area.min, "{case}: the column starts at the dock's outer corner");
            assert_eq!(cell.bottom(), area.bottom(), "{case}: the column ends at the dock's bottom");
            // The surfaces that start at the column's top: its body and its bar.
            let mut surfaces = opaque_rects_in(&shapes, cell);
            surfaces.retain(|r| near(r.rect.top(), cell.top()) && r.rect.width() > cell.width() / 2.0);
            let (body, parts): (Vec<_>, Vec<_>) = surfaces.iter().partition(|r| near(r.rect.bottom(), cell.bottom()));
            assert!(!body.is_empty(), "{case}: the body fills the column's height: {surfaces:?}");
            assert!(parts.iter().any(|r| r.rect.height() > 1.0), "{case}: the bar starts at the column's top: {surfaces:?}");
            for r in &surfaces {
                assert!(near(r.rect.left(), cell.left()), "{case}: a gap shows at the column's left: {r:?}");
                assert!(near(r.rect.right(), cell.right()), "{case}: a gap shows at the column's right: {r:?}");
                assert_eq!(r.corner_radius, egui::CornerRadius::ZERO, "{case}: a rounded corner shows: {r:?}");
            }
        }
    }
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

#[test]
fn parametric_pen_toggles_the_same_preference_as_the_menu() {
    let mut h = Harness::new();
    h.app.session.prefs.parametric_relations = true;
    h.app.select_tool("pen");
    h.frames(3);
    let before = h.app.session.prefs.pen_auto_relations;
    let toggle = h.named("Auto Relations", egui::accesskit::Role::CheckBox).expect("Auto Relations while the Pen is active");
    h.click(toggle.center());
    assert_eq!(h.app.session.prefs.pen_auto_relations, !before);
    h.app.run("sketch.autoRelations", json!({})).unwrap();
    assert_eq!(h.app.session.prefs.pen_auto_relations, before);
}

#[test]
fn parametric_inline_field_takes_focus_from_the_panel_and_recovers_from_errors() {
    use egui::{Key, Modifiers, accesskit::Role};
    let mut h = Harness::new();
    h.app.session.prefs.parametric_relations = true;
    let line = h.app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].clone();
    h.app.select_tool("selection");
    h.app.run("select.set", json!({"ids":[line]})).unwrap();
    h.app.run("sketch.panel", json!({})).unwrap();
    h.frames(4);
    let at = h.app.canvas_view().unwrap().to_screen(craft_geom::Point::new(140., 165.));
    let distance = h.icon("Distance").expect("distance choice");
    h.click(distance.center());
    h.frames(2);
    h.click(at);
    let field = h.named("Dimension value", Role::TextInput).expect("on-canvas input");
    assert!(field.contains(at), "{field:?} should contain {at:?}");
    let focused =
        |h: &Harness| h.nodes.iter().any(|(id, n)| Some(*id) == h.focus && n.role() == Role::TextInput && n.label() == Some("Dimension value"));
    assert!(focused(&h), "focus must move from the dock to the canvas");
    h.frame(vec![Event::Text("2 *".into())]);
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(2);
    assert!(focused(&h));
    assert!(h.app.run("parametric.inspect", json!({})).unwrap()["sketch"]["rules"].as_array().unwrap().is_empty());
    h.frame(vec![Event::Text("2 * 100 px".into())]);
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(2);
    assert!(h.text_field("Dimension value").is_none());
    let data = h.app.run("parametric.inspect", json!({})).unwrap();
    assert_eq!(data["sketch"]["rules"][0]["expression"], "2 * 100 px");
    assert!((data["measurements"][0].as_f64().unwrap() - 200.).abs() < 0.00001);
    h.click(at);
    h.frame(vec![Event::Text("500".into())]);
    h.press(Key::Escape, Modifiers::NONE);
    h.frames(2);
    assert!(h.text_field("Dimension value").is_none());
    assert_eq!(h.app.run("parametric.inspect", json!({})).unwrap()["sketch"], data["sketch"]);
}

#[test]
fn parametric_click_existing_value_keeps_keyboard_focus_when_its_flyout_opens() {
    use egui::{Key, Modifiers, accesskit::Role};
    let mut h = Harness::new();
    h.app.session.prefs.parametric_relations = true;
    let id = h.app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].clone();
    h.app.select_tool("selection");
    h.app.run("select.set", json!({"ids":[id]})).unwrap();
    h.frames(3);
    let at = h.app.canvas_view().unwrap().to_screen(craft_geom::Point::new(140., 165.));
    h.app.run("sketch.choose", json!({"kind":"distance"})).unwrap();
    h.click(at);
    h.frame(vec![Event::Text("240 px".into())]);
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(4);
    h.click(at);
    h.frames(4);
    assert!(
        h.nodes.iter().any(|(id, n)| Some(*id) == h.focus && n.role() == Role::TextInput && n.label() == Some("Dimension value")),
        "reopened field must be ready to type, got {:?}, location {:?}",
        h.nodes.iter().find(|(id, _)| Some(*id) == h.focus).map(|(_, n)| (n.label(), n.role())),
        h.text_field("Dimension value")
    );
    h.frame(vec![Event::Text("3 in".into())]);
    h.press(Key::Enter, Modifiers::NONE);
    h.frames(2);
    let data = h.app.run("parametric.inspect", json!({})).unwrap();
    assert_eq!(data["sketch"]["rules"].as_array().unwrap().len(), 1);
    assert_eq!(data["sketch"]["rules"][0]["expression"], "3 in");
    assert!((data["measurements"][0].as_f64().unwrap() - 216.).abs() < 0.00001);
}

#[test]
fn parametric_dock_icon_shows_the_panel_and_its_focused_dimension_editor() {
    use egui::accesskit::Role;
    let mut h = Harness::new();
    h.app.session.prefs.parametric_relations = true;
    let line = h.app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].clone();
    h.app.run("select.set", json!({"ids":[line]})).unwrap();
    h.frames(3);
    let icon = h
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == Role::Button && n.label() == Some("Parametric Relations"))
        .filter_map(|(_, n)| n.bounds())
        .find(|r| r.x0 >= h.canvas().right() as f64)
        .expect("dock icon");
    h.click(pos2(((icon.x0 + icon.x1) / 2.) as f32, ((icon.y0 + icon.y1) / 2.) as f32));
    h.frames(3);
    assert!(panel_body_shown(&h.app, "parametric"));
    assert!(h.tab("Parametric Relations").is_some());
    assert!(h.text_field("Name").is_some() && h.text_field("Formula").is_some());
    let distance = h.icon("Distance").expect("line length button");
    h.click(distance.center());
    h.frames(2);
    assert!(h.text_field("Value").is_some());
    h.frame(vec![Event::Text("135 pt".into())]);
    let apply = h.icon("Apply").expect("Apply in the dock");
    h.click(apply.center());
    let data = h.app.run("parametric.inspect", json!({})).unwrap();
    assert!((data["measurements"][0].as_f64().unwrap() - 135.).abs() < 0.0001);
    h.app.run("window.panel", json!({"panel":"parametric","toggle":true})).unwrap();
    h.frames(2);
    assert!(!panel_body_shown(&h.app, "parametric"));
}

#[test]
fn parametric_controls_follow_the_switch_even_with_an_open_panel() {
    use egui::accesskit::Role;
    let mut h = Harness::new();
    let line = h.app.run("path.create", json!({"d":"M60 80 L220 80"})).unwrap()["id"].clone();
    h.app.run("select.set", json!({"ids":[line]})).unwrap();
    for enabled in [false, true, false] {
        h.app.run("prefs.set", json!({"key":"parametricRelations","value":enabled})).unwrap();
        h.frames(3);
        let buttons = h.nodes.iter().filter(|(_, node)| node.role() == Role::Button && node.label() == Some("Parametric Relations")).count();
        assert_eq!(buttons, if enabled { 2 } else { 0 }, "tool rail and dock");
        assert_eq!(h.icon("All relations and dimensions").is_some(), enabled, "Properties");
        assert_eq!(h.app.run("sketch.panel", json!({})).is_ok(), enabled);
        h.frames(3);
        assert_eq!(panel_body_shown(&h.app, "parametric"), enabled);
        assert_eq!(h.text_field("Formula").is_some(), enabled);
        if !enabled {
            assert!(h.app.run("window.panel", json!({"panel":"parametric"})).is_err());
            assert!(h.app.run("sketch.wheel", json!({})).is_err());
        }
    }
    h.app.select_tool("pen");
    h.frames(3);
    assert!(h.named("Auto Relations", Role::CheckBox).is_none());
}

#[test]
fn parametric_disabled_stays_hidden_during_a_temporary_dock_reveal() {
    for toggle in [ChromeToggle::Panels, ChromeToggle::PanelsKeepTools] {
        let mut h = Harness::new();
        let tools = matches!(toggle, ChromeToggle::PanelsKeepTools);
        h.hide_panels(toggle);
        let layout = h.layout();
        request_chrome_toggle(&h.ctx, ViewportId::ROOT, ChromeToggle::Reveal(Some(RevealEdge::End)));
        h.frames(3);
        assert!(h.tab("Properties").is_some() && h.icon("swatches").is_some(), "the end dock is revealed");
        assert_eq!(column_rect(&h.app, crate::toolbar::TOOLS).is_some(), tools);
        assert!(h.icon("Parametric Relations").is_none(), "a reveal must respect the preference");
        assert_eq!(h.layout(), layout, "filtering the reveal must preserve the saved dock");
    }
}
