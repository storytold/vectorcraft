use vectorcraft_ui_egui::testing::steps::dialogs::effect_gallery::KEY;

pub(crate) use vectorcraft_ui_egui::dialogs::effect_gallery::*;

mod tests {
    use craft::ui::dialog::{DialogId, dialog_id};
    use serde_json::{Value, json};
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::VectorcraftApp;

    include!("../../../ui-egui/src/tests/support/dialogs/effect_gallery/tests.rs");

    #[test]
    fn localized_compact_gallery_pointer_applies_and_cancels() {
        use egui::accesskit::Role;
        use egui::{Event, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, TouchPhase, pos2, vec2};

        // The Japanese pass measures OK when the dialog opens and clicks it after other edits.
        crate::testing::wait_for_cjk_fonts();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let mut preview_heights = Vec::new();
        for language in ["en", "de", "ja"] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.interface_language = language.to_owned();
            let lang = app.ui_language();
            let ctx = app.ui_ctx().clone().unwrap();
            let time = std::cell::Cell::new(0.0);
            let frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                ctx.enable_accesskit();
                time.set(time.get() + 0.1);
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time.get()), screen_rect: Some(viewport), ..Default::default() })
            };
            let locate = |app: &mut VectorcraftApp, label: &str, role: Option<Role>| {
                frame(app, vec![]);
                let nodes = frame(app, vec![]).platform_output.accesskit_update?.nodes;
                let node = nodes.iter().map(|(_, node)| node).find(|node| {
                    let named = node.label() == Some(label)
                        || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label)));
                    named && role.is_none_or(|role| node.role() == role) && node.bounds().is_some()
                })?;
                let bounds = node.bounds()?;
                Some(Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32)))
            };
            let click = |app: &mut VectorcraftApp, at: Pos2| {
                assert!(viewport.contains(at), "{language}: pointer target is outside the actual 800 × 500 viewport: {at:?}");
                frame(app, vec![Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    frame(app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
                }
                frame(app, vec![]);
                frame(app, vec![]);
            };
            let reach = |app: &mut VectorcraftApp, name: &str, role: Option<Role>, x: f32| {
                let mut found = None;
                for _ in 0..7 {
                    found = locate(app, name, role);
                    if let Some(rect) = found.filter(|rect| viewport.contains(rect.center())) {
                        return rect;
                    }
                    frame(app, vec![Event::PointerMoved(pos2(x, 310.0))]);
                    frame(
                        app,
                        vec![Event::MouseWheel {
                            unit: MouseWheelUnit::Point,
                            delta: vec2(0.0, -110.0),
                            phase: TouchPhase::Move,
                            modifiers: Modifiers::NONE,
                            source: MouseWheelSource::Unknown,
                        }],
                    );
                }
                panic!("{language}: {name} cannot be reached in the actual viewport: {found:?}");
            };
            let label = |name: &'static str| crate::i18n::tr(lang, name);

            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let node = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let history = app.session.active().unwrap().history.undo.len();
            frame(&mut app, vec![]);
            assert_eq!(ctx.content_rect(), viewport);
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let gallery = locate(&mut app, label("Effect Gallery"), Some(Role::Dialog)).expect("localized Effect Gallery");
            let picture = locate(&mut app, label("Preview"), Some(Role::Image)).expect("localized preview image");
            let ok = locate(&mut app, label("OK"), Some(Role::Button)).expect("localized OK button");
            eprintln!("{language}: window {viewport:?}, Gallery {gallery:?}, picture {picture:?}, OK {ok:?}");
            preview_heights.push((language, picture.height()));
            assert!(app.session.in_interaction(), "{language}: initial live preview is active");

            let cutout_label = crate::i18n::effect_name(lang, "artistic.cutout").unwrap();
            let cutout = reach(&mut app, &cutout_label, None, 330.0);
            click(&mut app, cutout.center());
            assert_eq!(
                effects(&app, node).first().map(|effect| effect.id.as_str()),
                Some("artistic.cutout"),
                "{language}: filter click updates preview"
            );

            let levels_label = label("Levels");
            let levels = if let Some(rect) = locate(&mut app, levels_label, None) {
                rect
            } else {
                let rect = reach(&mut app, "Levels", None, 550.0);
                eprintln!("{language}: generic setting shown as Levels instead of {levels_label}");
                rect
            };
            let preview = reach(&mut app, label("Preview"), Some(Role::CheckBox), 550.0);
            eprintln!("{language}: Cutout {cutout:?}, Levels {levels:?}, Preview checkbox {preview:?}");
            assert!(viewport.contains(levels.center()), "{language}: Levels numeric field is reachable");
            click(&mut app, preview.center());
            assert!(effects(&app, node).is_empty(), "{language}: turning Preview off restores the original");
            click(&mut app, ok.center());
            let applied = effects(&app, node);
            assert_eq!(applied.len(), 1, "{language}: pointer OK applies one effect");
            assert_eq!(applied[0].id, "artistic.cutout");
            assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
            assert!(!app.session.in_interaction());

            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let cancel = locate(&mut app, label("Cancel"), Some(Role::Button)).expect("localized Cancel button");
            assert!(app.session.in_interaction(), "{language}: reopening starts another preview");
            click(&mut app, cancel.center());
            let after_cancel = effects(&app, node);
            assert_eq!(after_cancel.len(), 1, "{language}: pointer Cancel discards only the second preview");
            assert_eq!(after_cancel[0].id, "artistic.cutout");
            assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
            assert!(!app.session.in_interaction());
        }
        assert!(preview_heights.iter().all(|(_, height)| *height >= 64.0), "the preview is an artwork sample: {preview_heights:?}");
    }

    #[test]
    fn the_narrow_filter_gallery_elides_a_long_word_and_shows_it_on_hover() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::tooltip::DELAY;

        const NAME: &str = "Underpainting";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
        panel.room(egui::vec2(800.0, 600.0)).frame();
        panel.app().run("ui.effectGalleryDialog", json!({})).unwrap();
        panel.frame();
        panel.frame();

        let start = panel.painted("Cutout").into_iter().next().expect("the Artistic category opens with Cutout");
        let caption = (0..8)
            .find_map(|_| {
                if let Some((rect, _, elided)) = panel.painted_runs(NAME).into_iter().find(|(rect, clip, _)| clip.contains(rect.center())) {
                    assert!(elided, "the gallery cuts the word at the end of the line");
                    return Some(rect);
                }
                panel.scroll_at(start.center(), -90.0);
                None
            })
            .expect("Underpainting can scroll into view in the Artistic grid");

        let whole = |panel: &Panel| panel.painted_runs(NAME).iter().filter(|(_, _, elided)| !elided).count();
        let before = whole(&panel);
        panel.frame_with(vec![egui::Event::PointerMoved(caption.center())]);
        panel.advance(DELAY + 0.1);
        panel.frame();
        panel.frame();
        assert!(whole(&panel) > before, "hovering the elided caption shows the full word");
    }

    /// The bounds of the first accessibility node named `label` (and of `role`, when given), in `window` points, at
    /// `scale` pixels to a point.
    fn bounds(app: &mut VectorcraftApp, window: egui::Rect, scale: f32, label: &str, role: Option<egui::accesskit::Role>) -> Option<egui::Rect> {
        let ctx = app.ui_ctx().clone().unwrap();
        let mut nodes = Vec::new();
        for _ in 0..3 {
            ctx.enable_accesskit();
            let mut input = egui::RawInput { screen_rect: Some(window), ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(scale);
            nodes = crate::testing::app_frame(app, &ctx, input).platform_output.accesskit_update.map(|update| update.nodes).unwrap_or_default();
        }
        let node = nodes.iter().map(|(_, node)| node).find(|node| {
            let named = node.label() == Some(label)
                || node.labelled_by().iter().any(|id| nodes.iter().any(|(key, name)| key == id && name.label() == Some(label)));
            named && role.is_none_or(|role| node.role() == role) && node.bounds().is_some()
        })?;
        let b = node.bounds()?;
        Some(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
    }

    /// The preview stands at the start beside the category folders and the settings, side by side, and is larger
    /// than a filter's thumbnail; in a short window the dialog still fits, and at twice the density the preview keeps
    /// its size in points. Brazilian Portuguese has the longest labels of the reported layout.
    #[test]
    fn gallery_layout_puts_preview_folders_and_settings_side_by_side() {
        use egui::accesskit::Role;
        use egui::{Pos2, Rect, vec2};

        let cases = [
            ("en", vec2(1280.0, 800.0), 1.0),
            ("en", vec2(1280.0, 800.0), 2.0),
            ("pt-br", vec2(1280.0, 800.0), 1.0),
            ("pt-br", vec2(900.0, 560.0), 1.0),
        ];
        let mut widths = Vec::new();
        for (language, size, scale) in cases {
            let window = Rect::from_min_size(Pos2::ZERO, size);
            let bounds = |app: &mut VectorcraftApp, label: &str, role| bounds(app, window, scale, label, role);
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.interface_language = language.to_owned();
            let lang = app.ui_language();
            let label = |name: &'static str| crate::i18n::tr(lang, name);
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
            bounds(&mut app, "", None);
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            let at = format!("{language} at {size:?} scale {scale}");
            let gallery = bounds(&mut app, label("Effect Gallery"), Some(Role::Dialog)).expect("the gallery");
            let preview = bounds(&mut app, label("Preview"), Some(Role::Image)).expect("the preview");
            // A filter of the folder that opens with the gallery; the stack's one layer is another filter.
            let cutout = crate::i18n::effect_name(lang, "artistic.cutout").unwrap();
            let tile = bounds(&mut app, &cutout, None).expect("the Cutout tile");
            // The settings' Filter select is named by the framework's own words, which this check reads in English.
            let filter = bounds(&mut app, "Filter", None);
            assert!(filter.is_some() || language != "en", "{at}: the settings' Filter select");
            let ok = bounds(&mut app, label("OK"), Some(Role::Button)).expect("OK");
            assert_eq!(app.ui_ctx().as_ref().unwrap().pixels_per_point(), scale, "{at}: the window's density");
            if language == "en" {
                widths.push(preview.width());
            }
            eprintln!("{at}: gallery {gallery:?}, preview {preview:?}, tile {tile:?}, filter {filter:?}, OK {ok:?}");
            assert!(window.contains_rect(gallery), "{at}: the gallery fits the window: {gallery:?}");
            assert!(gallery.contains_rect(preview) && gallery.contains_rect(ok), "{at}: the preview and OK are inside the gallery");
            assert!(preview.right() <= tile.left(), "{at}: the folders stand after the preview: {preview:?} {tile:?}");
            assert!(preview.top() < tile.bottom() && tile.top() < preview.bottom(), "{at}: the preview and the folders share a line");
            assert!(preview.width() > 2.0 * tile.width(), "{at}: the preview is larger than a thumbnail: {preview:?} {tile:?}");
            if let Some(filter) = filter {
                assert!(tile.right() <= filter.left(), "{at}: the settings stand after the folders: {tile:?} {filter:?}");
            }
        }
        assert!((widths[0] - widths[1]).abs() <= 1.0, "the preview keeps its size in points at twice the density: {widths:?}");
    }

    #[test]
    fn stack_preview_is_one_interaction() {
        let (mut app, ctx, node) = drawing();
        set(&app, &ctx, "effects", json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "the stack previews on the canvas");
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(!app.session.in_interaction());
        assert!(effects(&app, node).is_empty());
    }

    #[test]
    fn gallery_previews_and_applies_to_a_targeted_layer_without_selected_art() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        *app.ui_ctx_mut() = Some(ctx.clone());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let layer = app.run("layer.new", json!({"name": "Gallery target"})).unwrap()["id"].as_u64().unwrap();
        let art = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        app.run("object.lock", json!({"ids": [art]})).unwrap();
        app.run("select.none", json!({})).unwrap();
        assert!(app.run("ui.effectGalleryDialog", json!({})).is_err());
        app.run("layer.target", json!({"id": layer})).unwrap();
        assert!(app.session.doc().unwrap().selection.objects.is_empty());

        let stack = json!([{ "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } }]);
        let steps = app.session.doc().unwrap().history.undo.len();
        for confirm in [false, true] {
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            set(&app, &ctx, "effects", stack.clone());
            frame(&mut app, &ctx);
            assert!(app.session.in_interaction());
            assert_eq!(effects(&app, layer)[0].id, "artistic.cutout");
            assert!(effects(&app, art).is_empty());

            let dialogs = app.dialogs().unwrap();
            if confirm {
                assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id())));
                frame(&mut app, &ctx);
                assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id())));
                assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
                assert_eq!(effects(&app, layer)[0].id, "artistic.cutout");
                app.run("edit.undo", json!({})).unwrap();
            } else {
                assert!(dialogs.with(|host| host.cancel_by_id(&ctx, id())));
                frame(&mut app, &ctx);
            }
            assert!(!app.session.in_interaction());
            assert_eq!(app.session.doc().unwrap().history.undo.len(), steps);
            assert!(effects(&app, layer).is_empty());
            assert!(effects(&app, art).is_empty());
        }
    }

    #[test]
    fn stack_ok_is_one_undo_step() {
        let (mut app, ctx, node) = drawing();
        set(
            &app,
            &ctx,
            "effects",
            json!([
                { "filter": "artistic.cutout", "visible": true, "params": { "levels": 3 } },
                { "filter": "stylize.glowingEdges", "visible": false, "params": { "edgeWidth": 2 } }
            ]),
        );
        frame(&mut app, &ctx);
        let steps = app.session.active().unwrap().history.undo.len();
        // OK is held: the first answer files the batch, the pump commits it, the second closes the dialog.
        let dialogs = app.dialogs().unwrap();
        assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id())));
        let applied = effects(&app, node);
        assert_eq!(applied.len(), 2);
        assert_eq!(applied[0].id, "artistic.cutout");
        assert_eq!(applied[0].params.get("levels").and_then(Value::as_i64), Some(3));
        assert_eq!(applied[1].id, "stylize.glowingEdges");
        assert!(!applied[1].visible);
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);
    }

    /// A color picker opened over the gallery once its drawing has closed gives a color the RGB numbers of that drawing's
    /// profile, as one opened before did.
    #[test]
    fn the_color_picker_keeps_the_closed_drawings_profile() {
        use craft::ui::contract::Role;
        use vectorcraft_color::{Color, cms};

        if !crate::testing::in_own_process("dialogs::effect_gallery::tests::the_color_picker_keeps_the_closed_drawings_profile") {
            return;
        }
        let (mut panel, _) = two_neon_glows_in(cms::DISPLAY_P3);
        let numbers = |panel: &mut crate::tests::panel_harness::Panel| {
            let picker = press_swatch(panel);
            let (ctx, dialogs) = (panel.ctx().clone(), panel.app().dialogs().unwrap());
            dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!("#2a7b9d"))).unwrap();
            panel.frame();
            panel.frame();
            let numbers = ["Red", "Green", "Blue"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).expect("an RGB field"));
            dialogs.with(|host| host.cancel_by_id(&ctx, picker));
            panel.frame();
            panel.frame();
            numbers
        };
        let own = numbers(&mut panel);
        assert_ne!(own, ["42", "123", "157"], "the drawing's space gives the color other numbers than sRGB");
        crate::tests::panel_harness::behind_an_srgb_drawing(&mut panel.app(), Color::from_hex("#2a7b9d").unwrap());
        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        panel.frame();
        assert_eq!(numbers(&mut panel), own);

        // Opened again over another drawing, the gallery keeps that one's profile, not that of its first drawing.
        let (mut panel, _) = two_neon_glows();
        open_over_new_drawing(&mut panel, cms::DISPLAY_P3);
        panel.app().run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
        panel.frame();
        panel.app().session.execute("file.close", &json!({"index": 1})).unwrap();
        panel.frame();
        assert_eq!(numbers(&mut panel), own, "opened again");
    }

    /// Over a drawing whose working space is wider than sRGB, a picked color is applied in the numbers that show as it. A
    /// layer whose color nobody edits keeps its filter's default color.
    #[test]
    fn a_picked_color_is_applied_as_it_shows_and_a_default_color_is_kept() {
        use vectorcraft_color::{cms, value::color_value};

        if !crate::testing::in_own_process("dialogs::effect_gallery::tests::a_picked_color_is_applied_as_it_shows_and_a_default_color_is_kept") {
            return;
        }
        let (mut panel, node) = two_neon_glows_in(cms::DISPLAY_P3);
        let picker = press_swatch(&mut panel);
        let (ctx, dialogs) = (panel.ctx().clone(), panel.app().dialogs().unwrap());
        dialogs.with(|host| host.set_json_field(&ctx, picker, "color", json!("#336699"))).unwrap();
        assert!(dialogs.with(|host| host.confirm_by_id(&ctx, picker)), "the picker takes OK");
        panel.frame();
        hold_ok(&panel.app(), &ctx);
        panel.frame();
        let applied = effects(&panel.app(), node);
        let [picked, kept] = [0, 1].map(|layer: usize| &applied[layer].params["color"]);
        assert_eq!(color_value(picked).expect("a color").to_rgba8(1.0), [0x33, 0x66, 0x99, 0xff], "{picked}");
        assert_eq!(*kept, vectorcraft_effects::default_params("artistic.neonGlow").unwrap()["color"]);
    }

    fn second_drawing(app: &mut VectorcraftApp) -> u64 {
        app.run("file.new", json!({"width": 220, "height": 220})).unwrap();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
    }

    #[test]
    fn gallery_ownership_preview_resumes_in_the_opening_drawing() {
        let (mut app, ctx, original) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
        let other = second_drawing(&mut app);
        frame(&mut app, &ctx);
        assert!(effects(&app, other).is_empty(), "gallery preview reached the other drawing");
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
    }

    #[test]
    fn gallery_ownership_ok_refuses_the_other_drawing_and_can_retry() {
        let (mut app, ctx, original) = drawing();
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        let other = second_drawing(&mut app);
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app, &ctx);
        assert!(effects(&app, other).is_empty(), "gallery OK reached the other drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        hold_ok(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history + 1);
    }

    #[test]
    fn gallery_ownership_cancel_preserves_the_other_drawings_edit() {
        let (mut app, ctx, _) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "gallery Cancel ended the other drawing's edit");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn gallery_ownership_cancel_preserves_a_replaced_preview_in_the_same_drawing() {
        let (mut app, ctx, _) = drawing();
        ownership_stack(&app, &ctx);
        frame(&mut app, &ctx);
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id())));
        frame(&mut app, &ctx);
        assert!(app.session.in_interaction(), "gallery Cancel ended another preview on the same interaction");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn gallery_ownership_ok_refuses_a_reloaded_drawing() {
        let (mut app, ctx, original) = drawing();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let folder = vectorcraft_testkit::TempDir::new("effect-gallery-opening-revert");
        let path = folder.join("drawing.vectorcraft");
        app.run("file.saveAs", json!({"path": path})).unwrap();
        app.run("shape.rectangle", json!({"x": 80, "y": 80, "width": 30, "height": 30})).unwrap();
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reloaded = app.session.active().unwrap();
        assert_eq!(reloaded.uid, uid);
        assert_ne!(reloaded.reverts, generation);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let history = app.session.active().unwrap().history.undo.len();
        frame(&mut app, &ctx);
        assert!(effects(&app, original).is_empty(), "gallery OK reached the reloaded drawing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), history);
        super::open(&mut app, &json!({})).unwrap();
        ownership_stack(&app, &ctx);
        hold_ok(&app, &ctx);
        frame(&mut app, &ctx);
        assert_eq!(effects(&app, original)[0].id, "artistic.cutout");
    }
}
