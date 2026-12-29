mod tests {
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
    use serde_json::json;
    use vectorcraft_doc::NodeId;
    use vectorcraft_engine::Session;

    use crate::VectorcraftApp;

    #[test]
    fn gallery_cutout_setting_uses_its_localized_label() {
        // The Japanese pass measures Cutout in one frame and clicks it in a later one.
        crate::testing::wait_for_cjk_fonts();
        let viewport = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 500.0));
        let mut shown_labels = Vec::new();
        for (language, expected) in [("en", "Levels"), ("de", "Stufen"), ("ja", "レベル数")] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.interface_language = language.to_owned();
            let lang = app.ui_language();
            let ctx = app.ui_ctx().clone().unwrap();
            let mut time = 0.0;
            let mut frame = |app: &mut VectorcraftApp, events: Vec<Event>| {
                ctx.enable_accesskit();
                time += 0.1;
                crate::testing::app_frame(app, &ctx, RawInput { events, time: Some(time), screen_rect: Some(viewport), ..Default::default() })
            };
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let square = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            frame(&mut app, vec![]);
            assert_eq!(ctx.content_rect(), viewport);
            app.run("ui.effectGalleryDialog", json!({})).unwrap();
            frame(&mut app, vec![]);
            let nodes = frame(&mut app, vec![]).platform_output.accesskit_update.unwrap().nodes;
            let filter = crate::i18n::effect_name(lang, "artistic.cutout").unwrap();
            let bounds = nodes.iter().filter(|(_, node)| node.label() == Some(filter.as_str())).find_map(|(_, node)| node.bounds()).unwrap();
            let at = pos2((bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5);
            assert!(viewport.contains(at), "{language}: Cutout is reachable");
            frame(&mut app, vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
            }
            frame(&mut app, vec![]);
            let output = frame(&mut app, vec![]);
            let state = app.session.active().unwrap();
            let affected = &state.doc.node(NodeId(square)).unwrap().appearance.effects;
            assert_eq!(affected.first().map(|effect| effect.id.as_str()), Some("artistic.cutout"), "{language}: Cutout is previewed");

            let nodes = output.platform_output.accesskit_update.unwrap().nodes;
            let found = [expected, "Levels"].into_iter().find(|label| {
                nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(*label) && node.bounds().is_some_and(|b| viewport.contains(pos2(b.x0 as f32, b.y0 as f32))))
            });
            eprintln!("{language}: expected {expected:?}, found {found:?}");
            shown_labels.push(found);
        }
        assert_eq!(shown_labels, [Some("Levels"), Some("Stufen"), Some("レベル数")]);
    }
}
