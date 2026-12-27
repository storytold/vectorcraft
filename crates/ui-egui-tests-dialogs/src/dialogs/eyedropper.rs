use crate::dialogs::host;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::eyedropper::*;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    #[test]
    fn the_dialog_opens_the_trees_independently_and_paints_complete_labels() {
        use egui_kittest::kittest::Queryable;

        let app = VectorcraftApp::new(Session::new(), Default::default());
        let mut ready = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(480.0, 740.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut ready, true) {
                    crate::testing::install(ui.ctx());
                    app.adopt_context(ui.ctx());
                    return;
                }
                if let Some(dialogs) = app.dialogs() {
                    dialogs.with(|host| host.run(ui));
                }
                host::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(2);
        open(h.state_mut());
        h.run_steps(3);

        let labels = |shapes: &[egui::epaint::ClippedShape], name: &str| -> Vec<egui::Rect> {
            crate::tests::labels::painted_shapes(shapes)
                .into_iter()
                .filter_map(|(shape, transform, clip)| {
                    let egui::Shape::Text(text) = shape else { return None };
                    if text.galley.text() != name {
                        return None;
                    }
                    let bounds = transform * text.galley.rect.translate(text.pos.to_vec2());
                    assert!(bounds.left() >= clip.left() - 1.0 && bounds.right() <= clip.right() + 1.0, "{name} is clipped horizontally");
                    Some(bounds)
                })
                .collect()
        };
        assert!(labels(&h.output().shapes, "Dash Pattern").is_empty(), "Appearance starts closed");
        assert_eq!(labels(&h.output().shapes, "Character Style").len(), 2);

        h.get_by_label("Appearance Options, Eyedropper Picks Up").click();
        h.run_steps(2);
        let dash = labels(&h.output().shapes, "Dash Pattern");
        assert_eq!(dash.len(), 1, "only Picks Up opened");
        let picks_up = labels(&h.output().shapes, "Eyedropper Picks Up:")[0];
        let applies = labels(&h.output().shapes, "Eyedropper Applies:")[0];
        assert!((picks_up.top() - applies.top()).abs() < 1.0, "both headings stay aligned when only one tree expands");
        assert_eq!(labels(&h.output().shapes, "Miter Limit").len(), 1);
        assert!(dash[0].left() > labels(&h.output().shapes, "Focal Stroke")[0].left());

        h.get_by_label("Appearance Options, Eyedropper Applies").click();
        h.run_steps(2);
        assert_eq!(labels(&h.output().shapes, "Dash Pattern").len(), 2);
        h.get_by_label("Focal Stroke Options, Eyedropper Applies").click();
        h.run_steps(2);
        assert_eq!(labels(&h.output().shapes, "Dash Pattern").len(), 1, "only the Applies stroke group closed");

        h.get_by_label("Focal Stroke, Eyedropper Applies").click();
        h.run_steps(2);
        h.get_by_label("Dash Pattern, Focal Stroke, Eyedropper Picks Up").click();
        h.run_steps(2);
        h.get_by_label("OK").click();
        h.run_steps(3);
        let saved = h.state().session.prefs.eyedropper;
        assert!(!saved.apply.appearance.stroke.dash && !saved.apply.appearance.stroke.color);
        assert!(!saved.pick_up.appearance.stroke.dash && saved.pick_up.appearance.stroke.color);

        open(h.state_mut());
        h.run_steps(2);
        assert!(labels(&h.output().shapes, "Dash Pattern").is_empty());
        h.get_by_label("Appearance Options, Eyedropper Applies").click();
        h.run_steps(2);
        h.get_by_label("Focal Stroke, Eyedropper Applies").click();
        h.run_steps(2);
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert_eq!(h.state().session.prefs.eyedropper, saved);
    }
}
