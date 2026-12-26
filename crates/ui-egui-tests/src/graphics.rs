use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::graphics::*;

mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

    use super::*;
    use crate::Services;

    /// One headless frame of the whole window (800×600) in `ctx`.
    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
        crate::testing::app_frame(app, ctx, raw);
    }

    /// The name of texture `id` in `ctx`, if `ctx` has it.
    fn texture_name(ctx: &egui::Context, id: egui::TextureId) -> Option<String> {
        ctx.tex_manager().read().meta(id).map(|m| m.name.clone())
    }

    fn app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app
    }

    #[test]
    fn a_loss_is_reported_once_from_any_thread() {
        let (loss, ctx) = (GraphicsLoss::default(), crate::testing::ui_context());
        let (l, c) = (loss.clone(), ctx.clone());
        std::thread::spawn(move || {
            l.report(&c, "Unknown: driver reset");
            l.report(&c, "Destroyed");
        })
        .join()
        .unwrap();
        assert_eq!(loss.take().as_deref(), Some("Unknown: driver reset"), "the first report wins");
        assert_eq!(loss.take(), None, "handled once");
    }

    /// After the graphics are lost, the app uploads its canvas to the new context.
    #[test]
    fn the_app_uploads_everything_again_in_a_new_context() {
        let mut app = app();
        app.canvas.worker_started = true; // render on this thread
        let old = crate::testing::ui_context();
        for _ in 0..3 {
            frame(&mut app, &old);
        }
        let canvas = app.canvas.texture.as_ref().map(egui::TextureHandle::id).expect("the canvas is drawn");
        assert_eq!(texture_name(&old, canvas).as_deref(), Some("canvas"));

        // The host lost its graphics and started again: same app, new context.
        let new = crate::testing::ui_context();
        for _ in 0..3 {
            frame(&mut app, &new);
        }
        let canvas = app.canvas.texture.as_ref().map(egui::TextureHandle::id).expect("the canvas is drawn again");
        assert_eq!(texture_name(&new, canvas).as_deref(), Some("canvas"), "uploaded to the new context");
    }

    /// egui's own style is that of the interface theme, also when the system's mode changes while the app runs.
    #[test]
    fn the_interface_theme_sets_eguis_style_in_either_system_mode() {
        use egui::Theme;

        let mut app = app();
        let ctx = crate::testing::ui_context();
        for (brightness, theme) in [("mediumDark", Theme::Dark), ("light", Theme::Light)] {
            app.session.prefs.ui_brightness = brightness.into();
            for system in [Theme::Dark, Theme::Light] {
                for _ in 0..2 {
                    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
                    let raw = egui::RawInput { screen_rect, system_theme: Some(system), ..Default::default() };
                    crate::testing::app_frame(&mut app, &ctx, raw);
                }
                assert_eq!(ctx.theme(), theme, "{brightness} on a {system:?} system");
            }
        }
    }

    #[test]
    fn losing_the_graphics_keeps_recovery_copies_at_once() {
        let store = Arc::new(MemoryStore::default());
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
        assert!(app.graphics_lost("test"), "nothing modified: nothing to lose");
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app.session.prefs.autosave_recovery = false;
        assert!(app.graphics_lost("test"), "copied even with Data Recovery off");
        assert_eq!(store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count(), 1);
        // The copy holds all the confirmed work while a dialog previews its values.
        app.session.begin_interaction("Move").unwrap();
        app.session.active_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        assert!(app.graphics_lost("test"), "a preview is not work to lose");
        // Without a store the work isn't safe.
        assert!(!self::app().graphics_lost("test"));
    }
}
