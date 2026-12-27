//! Drops on the canvas: the effect of each payload, the cross-document symbol, the mesh hit rules and the carry out
//! of the canvas.

use craft_geom::Point;
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::panel_drag::PanelDrag;
use crate::{VectorcraftApp, canvas};

include!("../../../../ui-egui/src/tests/support/canvas/drops/tests.rs");

#[test]
fn a_swatch_drag_keeps_its_color_after_next_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let name = "Shared Swatch";
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("swatch.new", json!({"name": name, "color": "#ff0000"})).unwrap();
    let source = app.session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("swatch.new", json!({"name": name, "color": "#0000ff"})).unwrap();
    let target = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    let destination = app.session.active().unwrap().uid;
    app.run("window.previousDocument", json!({})).unwrap();

    let mut panel = Panel::new(app, |app, ui| {
        app.sync_views();
        ui.allocate_ui_with_layout(egui::vec2(280.0, 480.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            crate::panels::swatches::show(app, ui);
        });
        canvas::show(app, ui);
    });
    let label = "Shared Swatch, #ff0000";
    let from = panel.rect(label).center();
    let to = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    panel.drag_hold_role(label, Role::LIST_ITEM, to - from);
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the Swatches row starts a paint drag");
    panel.key(Key::F6, Modifiers::COMMAND);
    assert_eq!(panel.app().session.active().unwrap().uid, destination);
    assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the drag stays held during Next Document");
    panel.release();

    let app = panel.app();
    assert_eq!(app.session.active().unwrap().doc.node(target).unwrap().appearance.fill_paint(), source);
}

#[test]
fn linked_swatch_drops_stay_in_their_source_document() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::runtime::drag;
    use egui::{Key, Modifiers};

    for spot in [false, true] {
        for (different_drawing, same_name) in [(false, false), (true, false), (true, true)] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            let name = "Shared Swatch";
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("swatch.new", json!({"name": name, "color": "#ff0000", "global": true, "spot": spot})).unwrap();
            if different_drawing {
                app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            }
            if same_name {
                app.run("swatch.new", json!({"name": name, "color": "#0000ff", "global": true})).unwrap();
            }
            let target = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
            app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
            let destination = app.session.active().unwrap().uid;
            if different_drawing {
                app.run("window.previousDocument", json!({})).unwrap();
            }
            let mut panel = Panel::new(app, |app, ui| {
                app.sync_views();
                ui.allocate_ui_with_layout(egui::vec2(280.0, 480.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    crate::panels::swatches::show(app, ui);
                });
                canvas::show(app, ui);
            });
            let label = "Shared Swatch, #ff0000";
            let from = panel.rect(label).center();
            let to = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
            panel.drag_hold_role(label, Role::LIST_ITEM, to - from);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the Swatches row starts a paint drag");
            if different_drawing {
                panel.key(Key::F6, Modifiers::COMMAND);
            }
            assert_eq!(panel.app().session.active().unwrap().uid, destination);
            assert!(drag::active::<PanelDrag>(panel.ctx()).is_some(), "the drag stays active");
            panel.release();
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            let fill = doc.node(target).unwrap().appearance.fill_paint();
            if different_drawing {
                assert_eq!(fill, Paint::solid(Color::rgb8(0, 255, 0)), "the destination fill stays unchanged");
                assert_eq!(app.ui.status, "A linked color swatch can only be applied in its own document.");
                assert_eq!(doc.swatch(name).and_then(|s| s.paint.color()), same_name.then_some(Color::rgb8(0, 0, 255)));
            } else {
                assert_eq!(fill, doc.tint_paint(name, 1.0).unwrap(), "the fill remains linked to its swatch");
            }
        }
    }
}

#[test]
fn a_canvas_art_drag_cannot_make_a_graphic_style_after_file_revert() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::runtime::drag;

    struct SavedFile(std::path::PathBuf);
    impl Drop for SavedFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn canvas_and_styles(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        egui::Panel::top("audit-styles").exact_size(220.0).show(ui, |ui| crate::panels::graphic_styles::show(app, ui));
        canvas::show(app, ui);
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
    app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Drop Target"})).unwrap();
    let path = SavedFile(std::env::temp_dir().join(format!("vc-ui-artwork-drop-revert-{}.vectorcraft", std::process::id())));
    app.run("file.saveAs", json!({"path": path.0})).unwrap();
    assert!(path.0.is_file());
    app.run("paint.setFill", json!({"color": "#00ff00", "ids": [id.0]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.select_tool("selection");
    let mut panel = Panel::new(app, canvas_and_styles);
    let carry_to_style = |panel: &mut Panel| {
        let at = panel.app().canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
        let target = panel.rect("Drop Target").center();
        panel.frame_with(vec![Event::PointerMoved(at), button(at, true)]);
        panel.frame_with(vec![Event::PointerMoved(at + egui::vec2(20.0, 0.0))]);
        assert!(panel.app().session.active().unwrap().interaction.is_some(), "the Selection tool starts a move");
        panel.frame_with(vec![Event::PointerMoved(target)]);
        panel.frame();
        let carried = drag::active::<PanelDrag>(panel.ctx());
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { ids, .. }) if ids == &[id]), "the canvas starts the panel payload");
        assert!(drag::mark(panel.ctx()).is_some(), "Graphic Styles accepts artwork dragged from the current contents");
    };
    carry_to_style(&mut panel);

    let (uid, reverts) = {
        let app = panel.app();
        let state = app.session.active().unwrap();
        (state.uid, state.reverts)
    };
    panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
    let styles = |app: &VectorcraftApp| app.session.active().unwrap().doc.graphic_styles.len();
    let count = {
        let app = panel.app();
        let state = app.session.active().unwrap();
        assert_eq!((state.uid, state.reverts), (uid, reverts + 1));
        assert!(state.doc.node(id).is_some(), "the restored object keeps the same ID");
        styles(&app)
    };
    panel.frame();
    assert!(drag::mark(panel.ctx()).is_none());
    panel.release();
    assert_eq!(styles(&panel.app()), count, "a drag from discarded art cannot create a style from restored art");
    carry_to_style(&mut panel);
    panel.release();
    assert_eq!(styles(&panel.app()), count + 1, "a fresh drag can still create a style from the restored artwork");
}

/// A Selection, Direct Selection or Group Selection move that leaves the canvas hands the art to the drag session
/// with the ids the move started with, and the move waits where it was last.
#[test]
fn art_moved_off_the_canvas_is_carried_by_every_selection_tool() {
    for tool in ["selection", "directSelection", "groupSelection"] {
        let (mut app, ctx) = app_with_canvas();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap());
        app.run("select.none", json!({})).unwrap();
        app.select_tool(tool);
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let start = view.to_screen(Point::new(100.0, 100.0));
        frame(&mut app, &ctx, vec![Event::PointerMoved(start), button(start, true)]);
        frame(&mut app, &ctx, vec![Event::PointerMoved(start + egui::vec2(40.0, 0.0))]);
        assert!(app.session.active().unwrap().interaction.is_some(), "{tool}: the move is live");
        // The tab strip is off the canvas.
        frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(500.0, 2.0))]);
        frame(&mut app, &ctx, vec![]);
        let carried = craft::ui::runtime::drag::active::<PanelDrag>(&ctx);
        assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { ids, .. }) if ids == &[id]), "{tool}");
    }
}

/// A move of anchors stays a reshape: no art is handed to the panels.
#[test]
fn an_anchor_dragged_off_the_canvas_is_not_carried() {
    let (mut app, ctx) = app_with_canvas();
    let id = app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.run("select.anchors", json!({"id": id, "anchors": [[0, 0]]})).unwrap();
    frame(&mut app, &ctx, vec![]);
    let corner = app.canvas_view().unwrap().to_screen(Point::new(50.0, 50.0));
    frame(&mut app, &ctx, vec![Event::PointerMoved(corner), button(corner, true)]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(corner + egui::vec2(20.0, 0.0))]);
    frame(&mut app, &ctx, vec![Event::PointerMoved(Pos2::new(500.0, 2.0))]);
    frame(&mut app, &ctx, vec![]);
    assert!(craft::ui::runtime::drag::active::<PanelDrag>(&ctx).is_none());
}
