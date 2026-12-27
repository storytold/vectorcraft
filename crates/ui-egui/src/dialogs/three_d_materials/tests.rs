use super::*;
use crate::VectorcraftApp;
use crate::panel_drag::PanelDrag;
use crate::tests::panel_harness::Panel;
use craft::behavior::keyed;
use craft::ui::contract::ShowCollection as _;
use craft::ui::contract::{ListDrag, Role};
use craft::ui::list::{List, ListRow};
use craft::ui::runtime::drag;
use egui::Ui;
use serde_json::json;
use vectorcraft_effects::INFLATE;

fn draw_graphics(app: &mut VectorcraftApp, ui: &mut Ui) {
    let st = app.session.active().unwrap();
    let payload = PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
    ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
        let keys = keyed(&[0_usize], |key: &usize| *key);
        List::<usize>::new("Artwork")
            .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
            .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
    });
    if let Some(open) = &app.three_d_dialog {
        let data = open.data.read().unwrap();
        let _ = library(ui, &data, true, &mut None);
    }
}

#[test]
fn held_graphics_drag_is_refused_after_the_opening_drawing_reverts() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let dir = vectorcraft_testkit::TempDir::new("three-d-graphics-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let shape = app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("threeD.addGraphic", json!({"name": "Opening Graphic"})).unwrap();
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 120, "y": 90, "width": 45, "height": 40})).unwrap();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert!(app.session.set_active(0));
    app.run("select.set", json!({"ids": [shape]})).unwrap();

    let mut panel = Panel::new(app, draw_graphics);
    panel.room(egui::vec2(800.0, 820.0));
    super::super::three_d::open(&mut panel.app(), &json!({"effect": INFLATE}), None).unwrap();
    panel.frame();
    let from = panel.rect("Dragged artwork").center();
    let to = panel.rect("Opening Graphic").center();
    panel.drag_hold_role("Dragged artwork", Role::LIST_ITEM, to - from);
    assert!(drag::mark(panel.ctx()).is_some(), "the opening drawing's drag is accepted");
    assert!(panel.app().session.set_active(1));
    panel.frame();
    assert!(drag::mark(panel.ctx()).is_some(), "switching drawings retains the opening drawing's drag");

    {
        let mut app = panel.app();
        assert!(app.session.set_active(0));
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let restored = app.session.active().unwrap();
        assert_eq!(restored.uid, uid);
        assert_ne!(restored.reverts, generation);
        assert!(app.session.set_active(1));
    }
    panel.frame();
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the same drag is still in progress");
    assert!(drag::mark(panel.ctx()).is_none(), "the drop stops accepting artwork from the reverted generation");
    let _ = panel.rect("Opening Graphic");
    panel.release();
}
