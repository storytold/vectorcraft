//! Headless frames of panel fields whose scrub previews through the engine, with the field taken away while the
//! pointer still holds it.

use std::cell::Cell;

use craft::ui::contract::Role;
use serde_json::json;

use crate::tests::panel_harness::Panel;

use super::tests_appearance::{app_with_rect, run};
use super::*;

/// A panel's draw function.
type Draw = fn(&mut VectorcraftApp, &mut egui::Ui);

/// A field to scrub: its name, its panel, the document it edits and the drag that changes its value.
type Field = (&'static str, Draw, fn() -> VectorcraftApp, f32);

thread_local! {
    /// The panel [`show_until_removed`] draws, or `None` once the test takes it away.
    static SHOWN: Cell<Option<Draw>> = const { Cell::new(None) };
}

/// Draws the panel [`SHOWN`] names, with drags on number field bodies enabled, or a divider in its place, as the
/// window goes on drawing other panels.
fn show_until_removed(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::contract::Show as _;
    use craft::ui::display::Divider;
    use craft::ui::runtime::env::{ScrubDrags, with_env};
    let Some(show) = SHOWN.get() else {
        Divider::horizontal().show(ui);
        return;
    };
    with_env(
        ui,
        |env| {
            env.values.set(ScrubDrags::FieldAndLabel);
        },
        |ui| show(app, ui),
    );
}

/// The selected object's opacity and appearance, written out.
fn look(app: &VectorcraftApp) -> String {
    let st = app.session.active().unwrap();
    let n = st.doc.node(st.selection.objects[0]).unwrap();
    format!("{} {:?}", n.opacity, n.appearance)
}

/// The undo steps of the active document.
fn steps(app: &VectorcraftApp) -> usize {
    app.session.active().map_or(0, |st| st.history.undo.len())
}

/// A rectangle with a linear gradient fill, selected.
fn app_with_gradient() -> VectorcraftApp {
    let mut app = app_with_rect();
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    run(&mut app, "paint.setFill", json!({"gradient": {"stops": stops}}));
    app
}

/// A field scrub whose panel goes away while the pointer holds it keeps what it previewed as one undo step, and the
/// next preview starts from it.
#[test]
fn a_scrub_whose_field_goes_away_keeps_its_preview_as_one_step() {
    // Opacity starts at its 100% maximum, so its drag goes left.
    let fields: [Field; 3] = [
        ("Weight", stroke::show, app_with_rect, 24.0),
        ("Opacity", transparency::show, app_with_rect, -24.0),
        ("Angle", gradient::show, app_with_gradient, 24.0),
    ];
    for (name, show, app, dx) in fields {
        SHOWN.set(Some(show));
        let mut p = Panel::new(app(), show_until_removed);
        let before = look(&p.app());
        let base = steps(&p.app());
        p.drag_hold_role(name, Role::SPIN_BUTTON, egui::vec2(dx, 0.0));
        let scrubbed = look(&p.app());
        assert!(p.app().session.in_interaction(), "{name}: the scrub previews");
        assert_ne!(scrubbed, before, "{name}: the scrub changes the object");
        // The runtime evicts a field that has not shown for three passes and half a second.
        SHOWN.set(None);
        for _ in 0..3 {
            p.frame();
        }
        p.advance(1.0);
        for _ in 0..3 {
            p.frame();
        }
        assert!(!p.app().session.in_interaction(), "{name}: taking the field away ends its preview");
        assert_eq!(steps(&p.app()), base + 1, "{name}: the preview is one undo step");
        assert_eq!(look(&p.app()), scrubbed, "{name}: the object keeps what the scrub showed");
        p.release();
        live_run(&mut p.app(), "Move", "object.move", json!({"dx": 5, "dy": 0}), Live::Released);
        assert_eq!(look(&p.app()), scrubbed, "{name}: the next preview starts from what the scrub showed");
        assert_eq!(steps(&p.app()), base + 2, "{name}: the move is its own step");
        p.app().run("edit.undo", json!({})).unwrap();
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(look(&p.app()), before, "{name}: Undo takes the scrub back");
    }
}
