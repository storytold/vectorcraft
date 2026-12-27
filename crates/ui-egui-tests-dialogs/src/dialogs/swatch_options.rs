use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint, cms};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::swatch_options::*;

mod tests {
    use craft::ui::dialog::dialog_id;
    use craft::ui::testing::Fixture;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/swatch_options/tests.rs");

    #[test]
    fn a_gradient_swatch_preview_does_not_restore_a_renamed_link() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Ink", "color": "#cc3300", "spot": true})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": {"stops": [{"offset": 0, "swatch": "Ink"}, {"offset": 1, "color": "#ffffff"}]}}))
            .unwrap();
        let Paint::Gradient(mut draft) = app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint.clone() else { panic!("gradient swatch") };
        draft.gradient.stops[0].opacity = 0.4;
        open(&mut app, "Ramp").unwrap();
        set(&app, &ctx, &[("gradient", json!(draft))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        let current = |app: &VectorcraftApp| {
            let Paint::Gradient(gradient) = &app.session.active().unwrap().doc.swatch("Ramp").unwrap().paint else { panic!("gradient swatch") };
            gradient.gradient.stops[0].clone()
        };
        assert_eq!(current(&app).opacity, 0.4, "the ordinary Preview shows the draft");
        app.run("swatch.edit", json!({"name": "Ink", "newName": "Renamed ink"})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let visible = current(&app);
        assert_eq!(visible.swatch.as_deref(), Some("Renamed ink"));
        assert_eq!(visible.opacity, 1.0, "the stale draft is no longer previewed");
        let id = dialog_id(KIND);
        app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(current(&app), visible, "cancelling retains the external rename");
    }

    /// Draws Swatch Options open on a swatch of `gradient` (`swatch.new`'s parameter), and returns the window and the
    /// vertices of the preview.
    fn gradient_preview(gradient: Value) -> (Fixture, Vec<egui::epaint::Vertex>) {
        let mut fixture = Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
        fixture.room(egui::vec2(1000.0, 900.0));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        *app.ui_ctx_mut() = Some(fixture.ctx().clone());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Ramp", "gradient": gradient})).unwrap();
        open(&mut app, "Ramp").unwrap();
        let vertices = preview_vertices(&mut fixture);
        (fixture, vertices)
    }

    /// The vertices of the gradient picture above the editable ramp.
    fn preview_vertices(fixture: &mut Fixture) -> Vec<egui::epaint::Vertex> {
        fn walk(shape: egui::Shape, found: &mut Vec<Vec<egui::epaint::Vertex>>) {
            match shape {
                egui::Shape::Vec(inner) => inner.into_iter().for_each(|s| walk(s, found)),
                egui::Shape::Mesh(mesh) if mesh.vertices.iter().any(|v| v.color != mesh.vertices[0].color) => found.push(mesh.vertices.clone()),
                _ => {}
            }
        }
        // The first frame measures the dialog.
        fixture.frame(vec![]);
        fixture.frame(vec![]);
        let mut found = Vec::new();
        fixture.frame_shapes().into_iter().for_each(|s| walk(s, &mut found));
        let picture = fixture.by_label("Gradient preview").expect("the gradient picture is exposed");
        let mut meshes = found.into_iter().filter(|vertices| vertices.iter().all(|v| picture.rect.contains(v.pos)));
        let preview = meshes.next().expect("the gradient picture draws its mesh");
        assert!(meshes.next().is_none(), "one multicolor mesh inside the picture");
        preview
    }

    /// Two stops at one offset meet at a sharp edge in the preview: both colors stand on the same line, with no
    /// blend between them.
    #[test]
    fn a_gradient_swatch_preview_keeps_a_hard_stop() {
        let stops = json!([
            {"offset": 0.0, "color": "#ff0000"},
            {"offset": 0.5, "color": "#ff0000"},
            {"offset": 0.5, "color": "#0000ff"},
            {"offset": 1.0, "color": "#0000ff"},
        ]);
        let (_, vertices) = gradient_preview(json!({"kind": "linear", "stops": stops}));
        let (red, blue): (Vec<&egui::epaint::Vertex>, Vec<&egui::epaint::Vertex>) = vertices.iter().partition(|v| v.color.r() > v.color.b());
        let red_end = red.iter().map(|v| v.pos.x).fold(f32::MIN, f32::max);
        let blue_start = blue.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
        assert_eq!(red_end, blue_start, "red ends where blue starts");
        let colors: std::collections::HashSet<_> = vertices.iter().map(|v| v.color).collect();
        assert_eq!(colors, [egui::Color32::RED, egui::Color32::BLUE].into(), "no blend of the two");
    }

    /// The preview of a radial gradient spreads from its middle, and a see-through stop stays see-through.
    #[test]
    fn a_gradient_swatch_preview_follows_the_kind_and_opacity() {
        let stops = json!([{"offset": 0.0, "color": "#ffffff", "opacity": 0.5}, {"offset": 1.0, "color": "#000000"}]);
        let (_, vertices) = gradient_preview(json!({"kind": "radial", "stops": stops}));
        let bounds = egui::Rect::from_points(&vertices.iter().map(|v| v.pos).collect::<Vec<_>>());
        let alpha = |at: egui::Pos2| vertices.iter().min_by(|a, b| a.pos.distance(at).total_cmp(&b.pos.distance(at))).unwrap().color.a();
        let middle = alpha(bounds.center());
        assert!(middle < alpha(bounds.left_center()) && middle < alpha(bounds.right_center()), "clearest in the middle, across");
        assert!(middle < alpha(bounds.center_top()) && middle < alpha(bounds.center_bottom()), "clearest in the middle, down");
    }

    /// The preview keeps the colors of the document the dialog opened on while other profiles are active.
    #[test]
    fn a_gradient_swatch_preview_keeps_the_opening_profiles() {
        let stops = json!([{"offset": 0.0, "color": "#99cc33"}, {"offset": 1.0, "color": "#336699"}]);
        let (mut fixture, before) = gradient_preview(json!({"kind": "linear", "stops": stops}));
        let colors = |vertices: &[egui::epaint::Vertex]| vertices.iter().map(|v| v.color).collect::<Vec<_>>();
        let after = cms::with_active(display_p3(), || preview_vertices(&mut fixture));
        assert_eq!(colors(&after), colors(&before));
    }

    /// Document and selection edits restart the same draft and survive cancellation; restoring a
    /// missing target lets the same failed draft preview again.
    #[test]
    fn swatch_preview_preserves_outside_edits_and_retries_after_failure() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Source", "color": "#123456"})).unwrap();
        let original = swatch(&app, "Source").0;
        let edited = Color::rgb8(0x33, 0x66, 0x99);
        open(&mut app, "Source").unwrap();
        set(&app, &ctx, &[("color", json!(edited))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited));
        let revision = app.session.active().unwrap().revision;
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().revision, revision, "an unchanged shown preview is reused");
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let rectangle = vectorcraft_doc::NodeId(id);
        assert_eq!(swatch(&app, "Source").0, original, "outside edits run below the preview");
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited), "the same draft previews again after an outside edit");
        for command in ["select.none", "select.all"] {
            let baseline = app.session.active().unwrap().interaction.as_ref().unwrap().doc.clone();
            app.run(command, json!({})).unwrap();
            assert!(
                Arc::ptr_eq(&baseline, &app.session.active().unwrap().interaction.as_ref().unwrap().doc),
                "selection keeps the document baseline"
            );
            assert_eq!(swatch(&app, "Source").0, original, "selection changes remove the shown preview");
            crate::dialogs::host::pump(&mut app, &ctx);
            assert_eq!(swatch(&app, "Source").0, Some(edited), "the unchanged draft previews again after {command}");
            let revision = app.session.active().unwrap().revision;
            crate::dialogs::host::pump(&mut app, &ctx);
            assert_eq!(app.session.active().unwrap().revision, revision, "the restored preview is reused");
        }
        app.run("swatch.delete", json!({"name": "Source"})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        let failed = app.session.active().unwrap().doc.clone();
        assert!(failed.swatch("Source").is_none(), "the missing target makes the preview fail");
        let revision = app.session.active().unwrap().revision;
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(app.session.active().unwrap().doc, failed, "a refused preview changes nothing");
        assert_eq!(app.session.active().unwrap().revision, revision, "an unchanged failed preview is reused");
        let recreated = Color::rgb8(0xab, 0xcd, 0xef);
        app.run("swatch.new", json!({"name": "Source", "color": recreated})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(edited), "restoring the target allows the unchanged draft to preview");
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(swatch(&app, "Source").0, Some(recreated), "the outside replacement survives cancellation");
        assert!(app.session.active().unwrap().doc.node(rectangle).is_some(), "the outside artwork survives cancellation");
    }

    #[test]
    fn swatch_options_refuses_a_matching_name_in_another_drawing() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Twin", "color": "#123456"})).unwrap();
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("swatch.new", json!({"name": "Twin", "color": "#6789ab"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap();
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        let other = swatch(&app, "Twin");
        activate(&mut app, 0);
        open(&mut app, "Twin").unwrap();
        set(&app, &ctx, &[("name", json!("Source paint")), ("preview", json!(false))]);
        activate(&mut app, 1);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        dialogs.with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the other drawing's edit stays active");
        assert_eq!(swatch(&app, "Twin"), other);

        app.session.cancel_interaction().unwrap();
        activate(&mut app, 0);
        dialogs.with(|h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Source paint").is_some());
    }

    #[test]
    fn swatch_options_waits_for_another_preview_in_the_original_drawing() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Editable", "color": "#123456"})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 30})).unwrap();
        open(&mut app, "Editable").unwrap();
        set(&app, &ctx, &[("name", json!("Renamed")), ("preview", json!(false))]);
        app.session.begin_interaction("An independent preview").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KIND);
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.in_interaction());
        assert!(app.session.active().unwrap().doc.swatch("Renamed").is_none());

        app.session.cancel_interaction().unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Renamed").is_some());
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn reopening_swatch_options_rolls_back_the_replaced_preview() {
        let (ctx, mut app) = setup();
        for name in ["First color", "Second color"] {
            app.run("swatch.new", json!({"name": name, "color": "#123456"})).unwrap();
        }
        open(&mut app, "First color").unwrap();
        set(&app, &ctx, &[("name", json!("Temporary name")), ("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("Temporary name").is_some());
        open(&mut app, "Second color").unwrap();
        assert!(app.session.active().unwrap().doc.swatch("First color").is_some());
        assert!(app.session.active().unwrap().doc.swatch("Temporary name").is_none());

        set(&app, &ctx, &[("name", json!("New name")), ("preview", json!(false))]);
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch("New name").is_some());
        assert!(app.session.active().unwrap().doc.swatch("First color").is_some());
    }

    #[test]
    fn swatch_options_cannot_preview_or_rename_a_restored_swatch() {
        let (ctx, mut app) = setup();
        app.run("swatch.new", json!({"name": "Editable", "color": "#123456"})).unwrap();
        let dir = vectorcraft_testkit::TempDir::new("swatch-options-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("swatch.edit", json!({"name": "Editable", "color": "#654321"})).unwrap();
        open(&mut app, "Editable").unwrap();
        let name = "Renamed";
        set(&app, &ctx, &[("name", json!(name)), ("preview", json!(true))]);
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch(name).is_some());

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.session.active().unwrap().doc.swatch(name).is_none());
        let color = swatch(&app, "Editable").0.unwrap();
        assert_eq!(color.to_hex(), "#123456");
        let id = dialog_id(KIND);
        crate::tests::picks::answer_dialog(&mut app, id, &[], true);
        assert!(matches!(app.dialogs().unwrap().with(|h| h.held_state(id)), Some(craft::ui::dialog::HeldOk::Refused(_))));
        assert!(app.session.active().unwrap().doc.swatch(name).is_none());

        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        open(&mut app, "Editable").unwrap();
        crate::tests::picks::answer_dialog(&mut app, id, &[("name", json!(name))], true);
        assert!(app.session.active().unwrap().doc.swatch(name).is_some());
    }
}
