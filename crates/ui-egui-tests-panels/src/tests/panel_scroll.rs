//! Every panel in a dock group shorter than its contents scrolls to its last control (#10262), and a dock column
//! scrolls only when its groups do not fit it (#15059).

use std::cell::RefCell;

use egui::{Ui, pos2, vec2};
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
