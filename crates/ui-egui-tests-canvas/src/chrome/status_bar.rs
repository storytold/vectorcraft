use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::testing::steps::chrome::status_bar::test_readout_region;

mod tests {
    use super::*;

    /// The whole window runs one pass in each of thirty frames that write a new frame time in the status bar.
    #[test]
    fn a_window_whose_frame_time_changes_runs_one_pass_a_frame() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.session.prefs.show_status_bar_timings = true;
        let ctx = app.ui_ctx().clone().unwrap();
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let mut time = 0.0;
        let mut frame = |ms: f64| {
            time += 0.25;
            app.now_override = Some(time);
            app.perf.frame_ms = ms;
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0)));
            let input = egui::RawInput { time: Some(time), screen_rect, ..Default::default() };
            crate::testing::app_frame(&mut app, &ctx, input).platform_output.num_completed_passes
        };
        for _ in 0..8 {
            frame(4.0);
        }
        let passes: Vec<_> = (0..30_u32).map(|n| frame(4.5 + f64::from(n) * 0.5)).collect();
        assert_eq!(passes, vec![1; 30], "a new frame time costs no extra pass");
    }

    /// In the window's status band, the Rotation menu, the artboard navigator and its arrows sit on the bar's line,
    /// centered at the height of the Zoom field's presets button.
    #[test]
    fn the_navigation_controls_sit_on_the_zoom_fields_line() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("artboard.new", json!({"x": 400, "y": 50, "width": 100, "height": 80, "name": "Back"})).unwrap();
        let ctx = crate::testing::ui_context();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let mut out = None;
        // A memoized view moves to the bar's line by the extent its last run took, so a later frame shows it there.
        for frame in 0..4 {
            let raw = egui::RawInput { screen_rect: Some(screen), time: Some(f64::from(frame)), ..Default::default() };
            out = Some(crate::testing::app_frame(&mut app, &ctx, raw));
        }
        let out = out.unwrap();
        let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
        let bounds = |label: &str, role: egui::accesskit::Role| {
            let rects: Vec<egui::Rect> = nodes
                .iter()
                .filter(|(_, n)| n.label() == Some(label) && n.role() == role)
                .filter_map(|(_, n)| n.bounds())
                .map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
                .collect();
            assert_eq!(rects.len(), 1, "one {label} ({role:?}) in the access tree: {rects:?}");
            rects[0]
        };
        let line = bounds("Zoom Presets", egui::accesskit::Role::Button).center().y;
        for (name, role) in [
            ("Rotation", egui::accesskit::Role::ComboBox),
            ("First Artboard", egui::accesskit::Role::Button),
            ("Previous Artboard", egui::accesskit::Role::Button),
            ("Artboard", egui::accesskit::Role::ComboBox),
            ("Next Artboard", egui::accesskit::Role::Button),
            ("Last Artboard", egui::accesskit::Role::Button),
        ] {
            let rect = bounds(name, role);
            let center = rect.center().y;
            assert!((center - line).abs() < 0.5, "{name} is centered at {center}, the Zoom field's line at {line}");
        }
    }
}
