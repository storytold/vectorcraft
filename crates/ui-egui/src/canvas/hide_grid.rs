//! The Perspective Grid's Hide Grid button beside the Plane Switching Widget, for the keyboard and screen readers.
//! The session draws the button and takes its presses (`Session::plane_widget_pointer`); here it is a focusable
//! canvas child named "Hide Grid", outlined while it has the focus, that Enter, Space or a screen reader's click
//! activates. While a modal window or the Command Palette is open, the button is unavailable.

use craft::behavior::kurbo::Point as DocPoint;
use craft::ui::canvas::CanvasSpace;
use craft::ui::runtime::access::{Politeness, announce};
use craft::ui::runtime::env::Env;
use egui::Ui;
use serde_json::json;
use vectorcraft_engine::ViewInfo;
use vectorcraft_tools::distort::perspective::PerspectiveGrid;
use vectorcraft_tools::distort::perspective::widget::WidgetPlace;

use crate::VectorcraftApp;
use crate::doc_windows::Win;

/// The button's id under window `win`'s canvas.
pub(super) fn button_id(win: Win) -> egui::Id {
    super::canvas_id(win).with("perspective hide grid")
}

/// Exposes the Hide Grid button while the canvas draws it (the grid and the widget show, and the button fits in the
/// window), and hides the grid when the button is activated.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, win: Win, view_info: ViewInfo) {
    let w = app.session.prefs.perspective_widget;
    let Some(st) = app.session.active().filter(|_| w.show && !crate::dialogs::three_d::gizmo_shown(app)) else { return };
    let g = PerspectiveGrid::current(&st.doc);
    if !g.visible {
        return;
    }
    let place = WidgetPlace { screen: view_info.screen.as_ref(), corner: w.position };
    let Some(quad) = g.hide_button_hit_at(&st.doc, 1.0 / view_info.zoom.max(1e-9), place) else { return };
    let corners = quad.map(|p| space.view.to_screen(DocPoint::new(p.x, p.y)));
    let rect = egui::Rect::from_points(&corners);
    let (id, canvas) = (button_id(win), super::canvas_id(win));
    let response = ui.interact(rect, id, egui::Sense::FOCUSABLE);
    ui.ctx().register_accesskit_parent(id, canvas);
    // A modal window or the Command Palette takes every press, as with the Quick Pen wheel's turns
    // (`quick_pen_wheel::arc_size`); the button then shows as unavailable and offers no click.
    let enabled = !app.ui.palette_open && !crate::panel_docking::modal_window_up(app);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, tl!("Hide Grid")));
    if enabled {
        ui.ctx().accesskit_node_builder(id, |node| node.add_action(egui::accesskit::Action::Click));
    }
    let keyed = enabled
        && response.has_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
    let clicked = enabled && ui.input(|i| i.num_accesskit_action_requests(id, egui::accesskit::Action::Click) > 0);
    if keyed || clicked {
        match app.run("perspective.grid.show", json!({"visible": false})) {
            // The button goes with the grid: the canvas takes the focus back and a reader hears the change.
            Ok(_) => {
                ui.ctx().memory_mut(|m| m.request_focus(canvas));
                announce(ui.ctx(), tl!("Perspective grid hidden."), Politeness::Polite);
            }
            Err(e) => app.ui.status = e,
        }
    } else if response.has_focus() {
        let c = Env::of(ui).tokens.tokens().color.line.focus;
        let focus = egui::Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3]);
        ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(2.0, focus), egui::StrokeKind::Outside);
    }
}
