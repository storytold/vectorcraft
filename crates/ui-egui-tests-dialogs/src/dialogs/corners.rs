use craft::ui::patterns::form_dialogs::HostedParamDialog;
use craft_geom::shapes::CornerKind;
use serde_json::{Value, json};
use vectorcraft_engine::doc::{LiveCorners, NodeId};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::corners::*;

mod tests {
    use super::*;
    use craft::ui::dialog::{DialogHost, dialog_id};
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::{LiveShape, NodeKind};
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/corners/tests.rs");

    /// Relative rounding gives each corner the percentage of its own maximum: a star's point and
    /// the inner corner beside it differ, and OK rounds both as one undo step.
    #[test]
    fn relative_radius_is_a_percentage_of_each_corners_own_maximum() {
        let (mut app, _) = app();
        let id = app.run("shape.star", json!({"cx": 200, "cy": 200, "radius1": 60, "radius2": 30})).unwrap()["id"].as_u64().unwrap();
        app.run("object.setLiveShape", json!({"id": id, "radius": 1})).unwrap();
        let lc = |app: &VectorcraftApp| {
            let n = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().clone();
            let c = LiveCorners::of(&n).unwrap();
            (c.radii_relative(), c.radius(0), c.radius(1), c.corner(0).unwrap().max_radius(), c.corner(1).unwrap().max_radius())
        };
        let (_, _, _, max0, max1) = lc(&app);
        assert!((max0 - max1).abs() > 1.0, "the corners' maximums differ: {max0} and {max1}");
        let steps = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
        let n = steps(&app);
        app.run("ui.corners", json!({"id": id, "corners": [0, 1]})).unwrap();
        set(&app, "radii", json!("relative"));
        set(&app, "radius", json!(50));
        confirm(&mut app);
        assert!(!is_open(&app));
        let (relative, f0, f1, _, _) = lc(&app);
        assert!(relative);
        assert!((f0 - 0.5).abs() < 1e-9 && (f1 - 0.5).abs() < 1e-9, "stored fractions: {f0} and {f1}");
        assert_eq!(steps(&app), n + 1, "one undo step");
        // The same values again change nothing and record no step.
        app.run("ui.corners", json!({"id": id, "corners": [0, 1]})).unwrap();
        set(&app, "radius", json!(50));
        confirm(&mut app);
        assert_eq!(steps(&app), n + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert!(!lc(&app).0, "undo brings back absolute radii");
    }

    /// #12608: a sheared square's corners are cut on its outline in the document, so a relative
    /// radius is the percentage of each of those corners' maximum, acute and obtuse alike.
    #[test]
    fn relative_radius_on_a_sheared_square_is_a_percentage_of_each_corner() {
        let (mut app, id) = app();
        app.run("object.transform", json!({"matrix": [1, 0, 1, 1, 0, 0]})).unwrap();
        app.run("ui.corners", json!({"id": id})).unwrap();
        set(&app, "radii", json!("relative"));
        set(&app, "radius", json!(25));
        confirm(&mut app);
        let LiveShape::Rectangle { radii, radii_relative: true, .. } = live(&app, id) else {
            panic!("not a relative live rectangle: {:?}", live(&app, id))
        };
        let [a, b, c, d] = radii.map(|r| (r - 0.25).abs());
        assert!(a.max(b).max(c).max(d) < 1e-9, "stored fractions: {radii:?}");
    }

    #[test]
    fn a_live_radius_edit_applies_to_the_corners_that_opened_the_dialog() {
        use craft::ui::testing::Fixture;
        use std::cell::RefCell;
        use std::rc::Rc;

        let (app, id) = app();
        let app = Rc::new(RefCell::new(app));
        let shown = app.clone();
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            let dialogs = app.dialogs().unwrap();
            dialogs.with(|host| host.run(ui));
            super::super::host::pump(&mut app, ui.ctx());
        });
        fixture.room(egui::vec2(880.0, 720.0));
        let undo = {
            let mut app = app.borrow_mut();
            *app.ui_ctx_mut() = Some(fixture.ctx().clone());
            app.run("ui.corners", json!({"id": id, "corners": [1, 3]})).unwrap();
            app.session.active().unwrap().history.undo.len()
        };
        fixture.settle();
        let radius = fixture.by_label("Radius:").or_else(|| fixture.by_label("Radius")).expect("the Corners radius field");
        fixture.click(&radius).key(egui::Key::A, egui::Modifiers::COMMAND).type_text("12").key(egui::Key::Tab, egui::Modifiers::NONE).settle();
        let ok = fixture.by_label("OK").expect("the Corners confirmation button");
        fixture.click(&ok).settle();

        let mut app = app.borrow_mut();
        assert_eq!(corners(&app, id).0, [0.0, 12.0, 0.0, 12.0], "OK applies the typed radius only to the opening corners");
        assert!(!is_open(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(corners(&app, id).0, [0.0; 4]);
    }
}
