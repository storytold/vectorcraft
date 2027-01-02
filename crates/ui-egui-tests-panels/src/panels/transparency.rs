use serde_json::{Value, json};
use vectorcraft_doc::{Knockout, NodeId};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::transparency::*;

mod tests {
    use super::*;
    use crate::panel_docking::PANEL_MIN_WIDTH;
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    include!("../../../ui-egui/src/tests/support/panels/transparency/tests.rs");

    fn test_png() -> Vec<u8> {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn gradient_mask_requires_one_unmasked_bitmap_target() {
        let mut app = new_app();
        let placed = run_cmd(
            &mut app,
            "file.place",
            json!({"name": "test.png", "dataBase64": vectorcraft_format::base64_encode(&test_png()), "link": false, "rect": [10, 10, 60, 60]}),
        );
        let image = placed["ids"][0].as_u64().unwrap();
        let other = run_cmd(&mut app, "shape.rectangle", json!({"x": 70, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap();
        run_cmd(&mut app, "select.set", json!({"ids": [image, other]}));
        let group = run_cmd(&mut app, "object.group", json!({}))["id"].as_u64().unwrap();
        let layer = app.session.active().unwrap().doc.default_layer().unwrap();
        run_cmd(&mut app, "layer.target", json!({"id": layer.0}));

        let mut panel = Panel::new(app, show);
        assert!(!panel.shows("Gradient Mask"), "a targeted layer is not an image target");
        panel.app().run("select.set", json!({"ids": [image, other]})).unwrap();
        panel.frame();
        assert!(!panel.shows("Gradient Mask"), "a multi-object selection does not offer the image-only action");
        panel.app().run("select.set", json!({"ids": [group]})).unwrap();
        panel.app().run("object.isolate", json!({"id": group})).unwrap();
        panel.app().run("select.set", json!({"ids": [image]})).unwrap();
        panel.frame();
        assert!(panel.shows("Gradient Mask"), "the image target remains visible in isolation");
        assert!(!panel.enabled("Gradient Mask"), "isolation keeps the one-image action disabled like Make Mask");
        panel.app().run("object.exitIsolation", json!({})).unwrap();
        panel.app().run("select.set", json!({"ids": [image]})).unwrap();
        panel.frame();
        assert!(panel.shows("Gradient Mask"), "one unmasked image offers the action");
        assert!(panel.enabled("Gradient Mask"), "leaving isolation restores the eligible action");
        panel.click("Gradient Mask");
        assert!(panel.app().session.active().unwrap().doc.mask_edit.is_some(), "the action enters mask editing");
        panel.app().run("transparency.stopEditingOpacityMask", json!({})).unwrap();
        panel.app().run("select.set", json!({"ids": [image]})).unwrap();
        panel.frame();
        assert!(!panel.shows("Gradient Mask"), "an existing mask suppresses the action");
    }

    #[test]
    fn transparency_shows_each_selected_symbol_parts_values() {
        let mut app = new_app();
        let rectangle = |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}));
        let left = rectangle(&mut app, 10)["id"].clone();
        let right = rectangle(&mut app, 50)["id"].clone();
        let instance = run_cmd(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].clone();
        run_cmd(
            &mut app,
            "transparency.set",
            json!({"id": instance, "opacity": 75, "blend": "screen", "isolate": true, "knockout": "on", "knockoutShape": true}),
        );
        run_cmd(&mut app, "symbol.instance.setAppearance", json!({"id": instance, "path": [0], "opacity": 50, "blend": "multiply"}));
        run_cmd(&mut app, "paint.setFill", json!({"id": instance, "color": "#123456"}));
        run_cmd(&mut app, "select.set", json!({"ids": [instance]}));

        let object_options = |app: &VectorcraftApp| {
            let info = app.session.transparency_info();
            (info.ids, info.isolate, info.knockout, info.knockout_shape)
        };
        let object = (vec![NodeId(instance.as_u64().unwrap())], Some(true), Some(Knockout::On), Some(true));
        assert_eq!(object_options(&app), object);

        let mut panel = Panel::new(app, show);
        let values = |panel: &Panel| (panel.value_role("Opacity", Role::SPIN_BUTTON), panel.value_role("Blend Mode", Role::COMBO_BOX));
        let whole = (Some("75%".to_owned()), Some("Screen".to_owned()));
        assert_eq!(values(&panel), whole);

        panel.app().run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("50%".into()), Some("Multiply".into())));
        assert_eq!(object_options(&panel.app()), object);
        panel.app().run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("50%".into()), Some("Multiply".into())));

        panel.app().run("symbol.instance.selectPart", json!({"id": instance, "path": [1]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("100%".into()), Some("Normal".into())));
        assert_eq!(object_options(&panel.app()), object);

        panel.app().run("select.set", json!({"ids": [instance]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), whole);
    }

    #[test]
    fn opacity_field_has_a_visible_label_before_it() {
        let mut app = new_app();
        run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        let panel = Panel::new(app, show);
        let field = panel.rect_role("Opacity", Role::SPIN_BUTTON);
        let labels: Vec<_> = panel.texts().into_iter().filter(|(t, r)| t.trim_end_matches(':') == "Opacity" && r.right() <= field.left()).collect();
        assert_eq!(labels.len(), 1, "one Opacity label painted before the field at {field:?}: {:?}", panel.texts());
    }

    /// At a panel's width the Blend Mode select, the Opacity label and the Opacity field sit on one line inside the
    /// panel, and the label and the blend mode are painted whole, not cut to an ellipsis.
    #[test]
    fn opacity_label_and_blend_mode_are_painted_whole_on_one_line() {
        for (selected, width) in [(false, 300.0), (false, PANEL_MIN_WIDTH), (true, PANEL_MIN_WIDTH), (true, 300.0)] {
            let mut app = new_app();
            if selected {
                run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
            }
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(width, 600.0));
            panel.frame();
            panel.frame();
            let at = format!("object selected: {selected}, {width} pt wide");
            let texts = panel.texts();
            let cut: Vec<_> = panel.elided_texts().into_iter().filter(|t| matches!(t.trim_end_matches(':'), "Opacity" | "Normal")).collect();
            assert!(cut.is_empty(), "{at}: the Opacity label and the blend mode are painted whole: cut {cut:?} of {texts:?}");
            let label =
                texts.iter().find(|(t, _)| t.trim_end_matches(':') == "Opacity").unwrap_or_else(|| panic!("{at}: no Opacity label: {texts:?}")).1;
            let (blend, field) = (panel.rect_role("Blend Mode", Role::COMBO_BOX), panel.rect_role("Opacity", Role::SPIN_BUTTON));
            assert!(
                blend.right() <= label.left() && label.right() <= field.left(),
                "{at}: the select, the label and the field: {blend:?} {label:?} {field:?}"
            );
            assert!(field.right() <= width + 0.5, "{at}: the field stays inside the panel: {field:?}");
            for r in [blend, label] {
                assert!((r.center().y - field.center().y).abs() <= 2.0, "{at}: {r:?} sits on the field's line: {field:?}");
            }
        }
    }

    /// The row of the art and mask thumbnails keeps room for the corner brackets round the thumbnail being edited: all
    /// four brackets are drawn whole inside their clip, not cut to two specks between the thumbnails, for an object
    /// without a mask, for a masked object and while its mask is being edited.
    #[test]
    fn the_mask_row_draws_the_brackets_round_the_edited_thumbnail_whole() {
        let rectangle =
            |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].clone();
        let brackets = |panel: &mut Panel| {
            let row = panel.rect("Opacity mask thumbnails").expand(8.0);
            panel
                .clipped_shapes()
                .into_iter()
                .filter(|(_, shape)| matches!(shape, egui::Shape::Path(path) if !path.closed && path.points.len() == 3))
                .map(|(clip, shape)| (clip, shape.visual_bounding_rect()))
                .filter(|(_, bounds)| row.contains_rect(*bounds))
                .collect::<Vec<_>>()
        };
        let mut plain = new_app();
        rectangle(&mut plain, 10);
        let mut masked = new_app();
        let object = rectangle(&mut masked, 10);
        let art = rectangle(&mut masked, 12);
        run_cmd(&mut masked, "transparency.makeOpacityMask", json!({"ids": [object, art]}));
        run_cmd(&mut masked, "select.set", json!({"ids": [object]}));
        let mut editing = new_app();
        rectangle(&mut editing, 10);
        run_cmd(&mut editing, "transparency.makeOpacityMask", json!({}));
        for (case, app) in [("no mask", plain), ("a mask", masked), ("editing the mask", editing)] {
            let mut panel = Panel::new(app, show);
            panel.frame();
            let marks = brackets(&mut panel);
            assert_eq!(marks.len(), 4, "{case}: four corner brackets mark the edited thumbnail: {marks:?}");
            for (clip, bounds) in &marks {
                assert!(clip.contains_rect(*bounds), "{case}: the bracket {bounds:?} is drawn whole inside its clip {clip:?}");
            }
        }
    }

    #[test]
    fn mixed_values_show_blank() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"opacity": 50, "blend": "Screen"}));
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        let blank = |v: Option<String>| v.is_none_or(|v| v.is_empty());
        // The opacity field is blank, and the blend mode menu has no mode: it reads as mixed.
        assert!(blank(panel.value("Opacity")));
        assert_eq!(panel.value("Blend Mode").as_deref(), Some("Mixed"));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [a]}));
        panel.frame();
        assert_eq!((panel.value("Opacity").as_deref(), panel.value("Blend Mode").as_deref()), (Some("50%"), Some("Screen")));
        // Nothing selected: the defaults for new art, disabled.
        run_cmd(&mut panel.app(), "select.none", json!({}));
        panel.frame();
        assert_eq!(panel.value("Opacity").as_deref(), Some("100%"), "a percent field reads its number and its unit");
        assert!(panel.shows("No Selection") && !panel.enabled("Opacity"));
    }

    /// The check boxes of the options that every selected object has.
    const OPTIONS: [&str; 4] = ["Clip", "Invert Mask", "Isolate Blending", "Opacity & Mask Define Knockout Shape"];

    /// What each box of [`OPTIONS`] shows, and whether it is enabled.
    fn options(panel: &Panel) -> [(Option<Mixed<bool>>, bool); 4] {
        OPTIONS.map(|name| (panel.toggled_role(name, Role::CHECK_BOX), panel.enabled_role(name, Role::CHECK_BOX)))
    }

    /// A 20 pt square at `x` with an opacity mask that clips.
    fn masked(app: &mut VectorcraftApp, x: f64) -> Value {
        let object = run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].clone();
        let art = run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10}))["id"].clone();
        run_cmd(app, "transparency.makeOpacityMask", json!({"ids": [object, art], "clip": true, "invert": false}));
        object
    }

    /// The boxes of Clip, Invert Mask, Isolate Blending and Opacity & Mask Define Knockout Shape are mixed while the
    /// selected objects differ. A click on a mixed box turns the option on for all of them in one undo step.
    #[test]
    fn options_that_differ_are_mixed_and_a_click_turns_them_on_for_every_object() {
        let mut app = new_app();
        let (a, b) = (masked(&mut app, 10.0), masked(&mut app, 50.0));
        run_cmd(&mut app, "transparency.set", json!({"ids": [a], "isolate": true, "knockoutShape": true}));
        run_cmd(&mut app, "transparency.setOpacityMask", json!({"ids": [b], "clip": false, "invert": true}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let same = |on: [bool; 4]| on.map(|on| (Some(Mixed::Same(on)), true));
        let mut panel = Panel::new(app, show);
        assert_eq!(options(&panel), same([true, false, true, true]));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        panel.frame();
        assert_eq!(options(&panel), same([false, true, false, false]));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [a, b]}));
        panel.frame();
        assert_eq!(options(&panel), [(Some(Mixed::Mixed), true); 4]);

        let steps = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();
        let before = panel.app().session.active().unwrap().doc.clone();
        for name in OPTIONS {
            let undo = steps(&panel);
            panel.click_role(name, Role::CHECK_BOX);
            panel.frame();
            assert_eq!(panel.toggled_role(name, Role::CHECK_BOX), Some(Mixed::Same(true)), "{name}");
            assert_eq!(steps(&panel), undo + 1, "{name}: one undo step");
        }
        for id in [&a, &b] {
            run_cmd(&mut panel.app(), "select.set", json!({"ids": [id]}));
            panel.frame();
            assert_eq!(options(&panel), same([true; 4]), "object {id}");
        }
        for _ in OPTIONS {
            run_cmd(&mut panel.app(), "edit.undo", json!({}));
        }
        assert!(panel.app().session.active().unwrap().doc == before, "each object has its own options back");
    }

    /// Clip and Invert Mask edit every mask of the selection, so they are enabled while the first object has no mask.
    /// Without any mask they show what a new mask starts with, and with nothing selected every option is off.
    #[test]
    fn mask_options_are_enabled_by_any_selected_mask() {
        let mut app = new_app();
        let plain = run_cmd(&mut app, "shape.rectangle", json!({"x": 80, "y": 10, "width": 10, "height": 10}))["id"].clone();
        let object = masked(&mut app, 10.0);
        run_cmd(&mut app, "transparency.setOpacityMask", json!({"ids": [object], "clip": false, "invert": true}));
        run_cmd(&mut app, "select.set", json!({"ids": [plain, object]}));
        let mut panel = Panel::new(app, show);
        let (off, on) = (Some(Mixed::Same(false)), Some(Mixed::Same(true)));
        assert_eq!(options(&panel), [(off, true), (on, true), (off, true), (off, true)]);
        panel.click_role("Clip", Role::CHECK_BOX);
        panel.frame();
        assert_eq!(options(&panel)[0], (on, true));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [plain]}));
        panel.frame();
        assert_eq!(options(&panel), [(on, false), (off, false), (off, true), (off, true)], "a new mask clips");
        run_cmd(&mut panel.app(), "select.none", json!({}));
        panel.frame();
        assert_eq!(options(&panel), [(on, false), (off, false), (off, false), (off, false)]);
    }

    /// The active Appearance row of several type paths stands for the matching row of each. Opacity and Blend Mode are
    /// mixed while those rows differ, and an edit sets every row in one undo step.
    #[test]
    fn active_rows_of_type_paths_that_differ_are_mixed_and_edited_together() {
        use egui::{Key, Modifiers};
        let mut app = new_app();
        let ids = [(0, 40, "Multiply"), (50, 60, "Normal")].map(|(y, opacity, blend)| {
            let id = run_cmd(&mut app, "text.create", json!({"x": 0, "y": y, "text": "Hi", "area": {"width": 80, "height": 40}}))["id"].clone();
            run_cmd(&mut app, "select.typePath", json!({"ids": [id]}));
            run_cmd(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
            run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
            run_cmd(&mut app, "transparency.set", json!({"opacity": opacity, "blend": blend}));
            id
        });
        run_cmd(&mut app, "select.typePath", json!({"ids": ids}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        let mut panel = Panel::new(app, show);
        let shown =
            |panel: &Panel| (panel.value_role("Opacity", Role::SPIN_BUTTON).unwrap_or_default(), panel.value("Blend Mode").unwrap_or_default());
        assert_eq!(shown(&panel), (String::new(), "Mixed".to_owned()));
        assert!(panel.enabled_role("Opacity", Role::SPIN_BUTTON) && panel.enabled("Blend Mode"));

        let steps = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();
        let undo = steps(&panel);
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("30");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!(shown(&panel), ("30%".to_owned(), "Mixed".to_owned()));
        assert_eq!(steps(&panel), undo + 1);
        let app = panel.app();
        let doc = &app.session.active().unwrap().doc;
        let rows = ids.map(|id| {
            let vectorcraft_doc::NodeKind::Text(t) = &doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
            let fill = t.type_path_paint.as_ref().unwrap().fill().unwrap();
            (fill.opacity, fill.blend.label())
        });
        assert_eq!(rows, [(0.3, "Multiply"), (0.3, "Normal")]);
    }

    /// An unfinished Opacity expression belongs to the object or Appearance row it was typed for: after the selection
    /// or the active row changes, the field shows the new target's value, even where it is the same, and further
    /// typing starts a new value instead of finishing the old expression.
    #[test]
    fn unfinished_opacity_does_not_reach_a_new_target() {
        use egui::{Key, Modifiers};
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let node = |panel: &Panel, id: &Value| panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        let shown = |panel: &Panel| panel.value_role("Opacity", Role::SPIN_BUTTON);
        let unfinished = |panel: &mut Panel| {
            panel.click_role("Opacity", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("20+");
        };
        let mut panel = Panel::new(app, show);
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("50%"), "the field shows the other object's value");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((node(&panel, &a).opacity, node(&panel, &b).opacity), (0.5, 0.01), "the typing gives the other object 1%, not 20+1");

        // The object and its first row both show 100%.
        run_cmd(&mut panel.app(), "transparency.set", json!({"opacity": 100}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": null}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("100%"), "the field shows the object's value");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        let n = node(&panel, &b);
        assert_eq!((n.opacity, n.appearance.items[0].opacity()), (0.01, 1.0), "the object takes 1% and the row keeps 100%");

        // Two parts of a dynamic symbol instance, both at 100%.
        run_cmd(&mut panel.app(), "transparency.set", json!({"ids": [a, b], "opacity": 100}));
        let instance = run_cmd(&mut panel.app(), "symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"}))["id"].clone();
        run_cmd(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [1]}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("100%"), "the field shows the other part's value");
    }

    /// Types `20+` into the panel's Opacity field without committing it.
    fn unfinished_opacity(panel: &mut Panel) {
        use egui::{Key, Modifiers};
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
    }

    /// Types `1` and Enter into the panel's focused Opacity field.
    fn finish_opacity(panel: &mut Panel) {
        panel.type_text("1");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    }

    /// The opacity of object `id` in the active document.
    fn opacity_of(panel: &Panel, id: &Value) -> f32 {
        panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().opacity
    }

    /// File › Revert drops an unfinished Opacity expression, though the reverted document has the same object,
    /// with the same opacity, selected again before the next frame.
    #[test]
    fn unfinished_opacity_is_dropped_by_file_revert() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"ids": [a], "opacity": 50}));
        let dir = vectorcraft_testkit::TempDir::new("opacity-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Opacity.vectorcraft")})).unwrap();
        // An unsaved change for Revert to undo, leaving the rectangle as saved.
        run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [a]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &a), 0.01, "Revert drops the unfinished value: 1%, not 20+1");
    }

    /// Undo drops an unfinished Opacity expression, though the object it takes away and the object made and selected
    /// after it have the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_undo() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "edit.undo", json!({}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the undone rectangle's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "Undo drops the unfinished value: 1%, not 20+1");
    }

    /// A canceled undo group drops an unfinished Opacity expression, though the object it takes away and the object
    /// made and selected after it have the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_a_canceled_undo_group() {
        let mut app = new_app();
        run_cmd(&mut app, "edit.undoGroup.begin", json!({}));
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "edit.undoGroup.end", json!({"cancel": true}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the canceled group's rectangle's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "the canceled group drops the unfinished value: 1%, not 20+1");
    }

    /// Discard Empty Type drops an unfinished Opacity expression when it takes back the step that made the empty
    /// text, though the object made and selected after it has the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_discard_empty_type() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "text.create", json!({"x": 10, "y": 40, "text": ""}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "text.discardEmpty", json!({"id": a}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the discarded text's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "Discard Empty Type drops the unfinished value: 1%, not 20+1");
    }

    /// The same objects selected in another order keep an unfinished Opacity expression.
    #[test]
    fn unfinished_opacity_stays_when_the_same_objects_are_selected_in_another_order() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        panel.frame();
        finish_opacity(&mut panel);
        assert_eq!((opacity_of(&panel, &a), opacity_of(&panel, &b)), (0.21, 0.21), "both objects take 20+1");
    }

    /// An active Appearance row is a row of the first selected object's stack: the same objects selected in another
    /// order, with the same row index active again, drop an unfinished Opacity expression typed for the first one's row.
    #[test]
    fn unfinished_row_opacity_is_dropped_when_another_object_comes_first() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        finish_opacity(&mut panel);
        let row = |panel: &Panel, id: &Value| {
            panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().appearance.items[0].opacity()
        };
        assert_eq!(row(&panel, &b), 0.01, "the first object's row takes 1%, not 20+1");
    }

    /// Equal row indices on characters and frames still name different editing targets.
    #[test]
    fn type_path_review_transparency_editor_resets_between_paint_owners() {
        use egui::{Key, Modifiers};
        let (mut app, id) = frame_selection_app();
        run_cmd(&mut app, "appearance.setItem", json!({"ids": [id], "index": 0, "opacity": 50}));
        run_cmd(&mut app, "appearance.setItem", json!({"index": 0, "opacity": 50}));
        run_cmd(&mut app, "select.set", json!({"ids": [id]}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        let mut panel = Panel::new(app, show);
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
        run_cmd(&mut panel.app(), "select.typePath", json!({"ids": [id]}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        let n = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { panic!("text") };
        assert_eq!(n.appearance.items[0].opacity(), 0.5);
        assert_eq!(t.type_path_paint.as_ref().unwrap().fill().unwrap().opacity, 0.01, "the new row receives 1%, not 20+1");
    }

    /// The Control bar also disables frame opacity until a paint row is active.
    #[test]
    fn type_path_review_control_bar_requires_a_frame_paint_row() {
        use egui::{Key, Modifiers};
        let (app, id) = frame_selection_app();
        let mut panel = Panel::new(app, crate::chrome::control_bar);
        panel.room(egui::vec2(2400.0, 120.0));
        panel.frame();
        assert!(!panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        panel.frame();
        assert!(panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
        panel.click_role("Opacity:", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("40");
        panel.key(Key::Enter, Modifiers::NONE);
        let n = panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { panic!("text") };
        assert!(t.type_path_paint.as_ref().unwrap().fill().unwrap().opacity < n.opacity);
        run_cmd(&mut panel.app(), "select.none", json!({}));
        panel.frame();
        assert!(!panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
    }
}
