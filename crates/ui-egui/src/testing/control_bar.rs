//! The Control bar and the Properties panel in a frame of their own: the text each paints and where, and a click on it.

use egui::{Event, PointerButton, Pos2, Rect, Shape, vec2};

use crate::{VectorcraftApp, chrome};

/// The texts in `shapes`, each with its rectangle, in paint order.
pub fn shapes_text(shapes: &[Shape]) -> Vec<(String, Rect)> {
    fn walk(s: &Shape, v: &mut Vec<(String, Rect)>) {
        match s {
            Shape::Text(t) => v.push((t.galley.text().to_string(), Rect::from_min_size(t.pos, t.galley.size()))),
            Shape::Vec(s) => s.iter().for_each(|s| walk(s, v)),
            _ => {}
        }
    }
    let mut v = vec![];
    shapes.iter().for_each(|s| walk(s, &mut v));
    v
}

/// The room the Control bar is drawn in: a wide window, as the bar leaves out the groups that rank last where it has no
/// room for them.
pub const CONTROL_ROOM: egui::Vec2 = vec2(2200.0, 900.0);

/// One frame of the Control bar with the app's frame input, as the hosts give it: its command buttons show their icons.
pub fn control_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) -> Vec<(String, Rect)> {
    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, CONTROL_ROOM)), events, ..Default::default() };
    let out = crate::testing::part_frame(app, ctx, raw, chrome::control_bar);
    shapes_text(&super::labels::flat_painted_shapes(&out.shapes))
}

/// Clicks the Control bar at `at`, then draws a frame of it.
pub fn click_control(app: &mut VectorcraftApp, ctx: &egui::Context, at: Pos2) {
    let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    control_frame(app, ctx, vec![Event::PointerMoved(at), press(true)]);
    control_frame(app, ctx, vec![press(false)]);
    control_frame(app, ctx, vec![]);
}

/// The texts of one frame of the Properties panel, `width` wide.
pub fn properties_frame(app: &mut VectorcraftApp, width: f32) -> Vec<(String, Rect)> {
    let ctx = crate::testing::ui_context();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 900.0));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
        crate::panels::properties::show(app, ui);
    });
    out.textures_delta.clear();
    shapes_text(&super::labels::flat_painted_shapes(&out.shapes))
}

/// Whether one of `texts` is `label`.
pub fn has(texts: &[(String, Rect)], label: &str) -> bool {
    texts.iter().any(|(t, _)| t == label)
}

/// The middle of the first of `texts` that is `label`.
pub fn at(texts: &[(String, Rect)], label: &str) -> Pos2 {
    texts.iter().find(|(t, _)| t == label).map(|(_, r)| r.center()).unwrap_or_else(|| panic!("no `{label}`"))
}
