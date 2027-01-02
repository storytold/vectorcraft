use craft::ui::{
    dialog::dialog_id,
    patterns::form_dialogs::{DialogFields, HostedParamDialog},
};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::blend_options::*;

mod tests {
    use super::*;
    use craft::ui::dialog::DialogHost;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::live::{BlendOrientation, BlendSpacing};
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/blend_options/tests.rs");

    /// The spacing of every blend in the active drawing.
    fn blends(app: &VectorcraftApp) -> Vec<BlendSpacing> {
        let mut found = vec![];
        app.session.doc().unwrap().doc.walk(|n| {
            if let NodeKind::Blend { spec, .. } = &n.kind {
                found.push(spec.spacing);
            }
        });
        found
    }

    /// A drawing with two rectangles selected.
    fn app_with_two_objects() -> VectorcraftApp {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        for x in [0, 200] {
            app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app
    }

    #[test]
    fn make_from_the_menu_previews_the_blend_and_ok_makes_it_as_one_step() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app), "Make opens Blend Options");
        assert_eq!(fields(&app).text("__target"), Some("make"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)], "the blend previews with the dialog's options");
        set(&app, "steps", json!(9));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(9)], "a changed value replaces the previewed blend");

        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), [BlendSpacing::Steps(9)]);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.prefs.blend_options.unwrap().spacing, BlendSpacing::Steps(9), "new blends start with the options chosen");
    }

    #[test]
    fn cancelling_make_leaves_the_drawing_and_history_as_they_were() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        let defaults = app.session.prefs.blend_options;
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("distance"));
        set(&app, "distance", json!(30));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Distance(30.0)]);

        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(blends(&app).is_empty(), "Cancel makes no blend");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "Cancel records no undo step");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().selection.objects.len(), 2, "the two objects stay selected");
        assert_eq!(app.session.prefs.blend_options, defaults);
    }

    #[test]
    fn make_preview_and_cancel_keep_an_outside_rectangle() {
        let mut app = app_with_two_objects();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)]);

        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        frame(&mut app);
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "the next preview keeps the outside edit");
        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "Cancel keeps the outside edit");
        assert!(blends(&app).is_empty(), "Cancel leaves no preview blend");
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_none(), "the rectangle has its own undo step");
    }

    #[test]
    fn make_with_preview_off_shows_nothing_until_ok() {
        let mut app = app_with_two_objects();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "preview", json!(false));
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        assert!(blends(&app).is_empty(), "nothing previews with Preview off");
        confirm(&mut app);
        assert_eq!(blends(&app).len(), 1);
        let id = app.session.selected_blend_ids()[0];
        assert_eq!(spec(&app, id.0).orientation, BlendOrientation::AlignToPath);
    }

    #[test]
    fn make_on_two_blends_opens_on_the_options_the_command_would_keep() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let mut made = vec![];
        for (y, options) in [(0, json!({"steps": 3})), (100, json!({"distance": 12, "orientation": "path"}))] {
            let ids: Vec<Value> =
                [0, 200].map(|x| app.run("shape.rectangle", json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
            app.run("select.set", json!({ "ids": ids })).unwrap();
            made.push(app.run(MAKE_CMD, options).unwrap()["id"].clone());
        }
        // Selected front one first: the command still takes the options of the first blend in paint order.
        app.run("select.set", json!({"ids": [made[1], made[0]]})).unwrap();
        app.run(MAKE_CMD, json!({})).unwrap();
        let expected = blends(&app);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(expected.len(), 1);

        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), expected, "OK without changes makes the blend the command makes");
    }

    #[test]
    fn make_ignores_options_of_a_blend_inside_a_selected_group() {
        let mut app = app_with_two_objects();
        let blend = app.run(MAKE_CMD, json!({"steps": 3})).unwrap()["id"].clone();
        let group = app.run("object.group", json!({})).unwrap()["id"].clone();
        let other = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [group, blend, other]})).unwrap();
        app.run(MAKE_CMD, json!({})).unwrap();
        let expected = blends(&app);
        app.run("edit.undo", json!({})).unwrap();

        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app));
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app), expected, "the selected roots supply the same options as the command");
    }

    #[test]
    fn a_selection_made_after_the_make_preview_is_kept_and_blended_instead() {
        let mut app = app_with_two_objects();
        let undo = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(4));
        frame(&mut app);
        assert_eq!(blends(&app), [BlendSpacing::Steps(4)]);

        app.run("select.none", json!({})).unwrap();
        frame(&mut app);
        assert!(blends(&app).is_empty(), "the preview of the old selection is rolled back");
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "Deselect stays in effect");
        confirm(&mut app);
        assert!(is_open(&app), "OK has nothing to blend");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);

        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(blends(&app).is_empty());
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "Cancel keeps the later selection");
        assert!(!app.session.in_interaction());
    }

    #[test]
    fn selecting_the_previewed_blend_with_another_object_blends_its_keys_and_that_object() {
        let mut app = app_with_two_objects();
        let pair: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let third = app.run("shape.rectangle", json!({"x": 100, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({ "ids": pair })).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        frame(&mut app);
        let previewed = app.session.selected_blend_ids();
        assert_eq!(previewed.len(), 1, "the blend of two previews and is selected");

        // A canvas selection can include the temporary blend that outside commands cannot address.
        app.session.select(|_, selection| selection.set([previewed[0], NodeId(third)])).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        let made = app.session.selected_blend_ids();
        let keys = match &app.session.doc().unwrap().doc.node(made[0]).unwrap().kind {
            NodeKind::Blend { children, .. } => children.len(),
            _ => panic!("not a blend"),
        };
        assert_eq!((blends(&app).len(), keys), (1, 3), "one blend of the two keys and the third object");
    }

    #[test]
    fn selecting_the_previewed_blend_with_another_object_restores_an_existing_blend_input() {
        let mut app = app_with_two_objects();
        let mut expected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
        let original = app.run("object.blend.make", json!({"steps": 3})).unwrap()["id"].as_u64().unwrap();
        let second = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let third = app.run("shape.rectangle", json!({"x": 100, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        expected.extend([second, third]);
        app.run("select.set", json!({"ids": [original, second]})).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(is_open(&app));
        frame(&mut app);
        let previewed = app.session.selected_blend_ids();
        assert_eq!(previewed.len(), 1, "the blend of the original blend and the second object previews and is selected");

        // A canvas selection can include the temporary blend that outside commands cannot address.
        app.session.select(|_, selection| selection.set([previewed[0], NodeId(third)])).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(blends(&app).len(), 1, "no empty blend is left behind");
        let made = app.session.selected_blend_ids();
        assert_eq!(made.len(), 1);
        let keys: Vec<u64> = match &app.session.doc().unwrap().doc.node(made[0]).unwrap().kind {
            NodeKind::Blend { children, .. } => children.iter().map(|child| child.id.0).collect(),
            _ => panic!("not a blend"),
        };
        assert_eq!(keys, expected, "one blend holds the original two keys, the second object and the third object");
    }

    #[test]
    fn make_needs_two_objects_and_the_command_itself_opens_no_dialog() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        crate::menus::invoke(&mut app, MAKE_CMD, json!({}));
        assert!(!is_open(&app), "one object gives no dialog");

        app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run(MAKE_CMD, json!({"steps": 3})).unwrap();
        assert!(!is_open(&app), "a script's Make runs without the dialog");
        assert_eq!(blends(&app), [BlendSpacing::Steps(3)]);
    }

    #[test]
    fn opening_blend_defaults_does_not_edit_a_later_selected_blend() {
        let (mut app, id) = app_with_smooth_blend();
        app.run("select.none", json!({})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("defaults"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        app.run("select.set", json!({"ids": [id]})).unwrap();

        let undo = app.session.active().unwrap().history.undo.len();
        confirm(&mut app);
        assert_eq!(spec(&app, id).spacing, BlendSpacing::SmoothColor, "a newly selected blend keeps its spacing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&app));

        app.run("select.none", json!({})).unwrap();
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(app.session.prefs.blend_options.unwrap().spacing, BlendSpacing::Steps(7));
    }

    #[test]
    fn opening_blend_options_for_a_selection_does_not_write_defaults() {
        let (mut app, id) = app_with_smooth_blend();
        let defaults = app.session.prefs.blend_options;
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("blend"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        app.run("select.none", json!({})).unwrap();

        frame(&mut app);
        assert_eq!(app.session.prefs.blend_options, defaults, "the blend preview leaves new-blend defaults intact");
        assert!(!app.session.in_interaction());
        confirm(&mut app);
        assert_eq!(app.session.prefs.blend_options, defaults);
        assert!(is_open(&app));

        app.run("select.set", json!({"ids": [id]})).unwrap();
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, id).spacing, BlendSpacing::Steps(7));
    }

    #[test]
    fn blend_options_preview_and_cancel_keep_an_outside_rectangle() {
        let (mut app, blend) = app_with_smooth_blend();
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        frame(&mut app);
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "the next preview keeps the outside edit");
        cancel(&mut app);
        assert!(!is_open(&app));
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_some(), "Cancel keeps the outside edit");
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor, "Cancel leaves no previewed options");
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.doc().unwrap().doc.node(NodeId(id)).is_none(), "the rectangle has its own undo step");
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
    }

    /// The option fields of the open dialog that are mixed.
    fn mixed(app: &VectorcraftApp) -> Vec<&'static str> {
        let fields = fields(app);
        ["spacing", "steps", "distance", "orientation"].into_iter().filter(|key| fields.is_mixed(key)).collect()
    }

    #[test]
    fn on_several_blends_ok_sets_only_the_fields_changed() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let blend = |app: &mut VectorcraftApp, y: f64, options: Value| {
            let ids: Vec<Value> =
                [0.0, 200.0].map(|x| app.run("shape.rectangle", json!({"x": x, "y": y, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
            app.run("select.set", json!({ "ids": ids })).unwrap();
            app.run("object.blend.make", options).unwrap()["id"].as_u64().unwrap()
        };
        let a = blend(&mut app, 0.0, json!({"spacing": "steps", "steps": 3}));
        let b = blend(&mut app, 100.0, json!({"spacing": "distance", "distance": 12, "orientation": "path"}));
        let both = |app: &VectorcraftApp| {
            let (sa, sb) = (spec(app, a), spec(app, b));
            ((sa.spacing, sa.orientation), (sb.spacing, sb.orientation))
        };
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        // OK on the mixed options keeps the ones of each blend and records no undo step.
        let (made, depth) = (both(&app), app.session.doc().unwrap().history.undo.len());
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(mixed(&app), ["spacing", "steps", "distance", "orientation"]);
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!((both(&app), app.session.doc().unwrap().history.undo.len()), (made, depth));
        // Changing only the orientation leaves each blend's spacing as it was.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        let path = BlendOrientation::AlignToPath;
        assert_eq!(both(&app), ((BlendSpacing::Steps(3), path), (BlendSpacing::Distance(12.0), path)));
        // Specified Steps with a count gives both blends that spacing and keeps their orientation.
        app.run("object.blend.options", json!({"id": b, "orientation": "page"})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(8));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(both(&app), ((BlendSpacing::Steps(8), path), (BlendSpacing::Steps(8), BlendOrientation::AlignToPage)));
        // With one mode, a differing count alone is mixed, and setting it keeps the orientations.
        app.run("object.blend.options", json!({"id": b, "steps": 5})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(mixed(&app), ["steps", "orientation"]);
        set(&app, "steps", json!(6));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(both(&app), ((BlendSpacing::Steps(6), path), (BlendSpacing::Steps(6), BlendOrientation::AlignToPage)));
        // The first blend's orientation, picked while mixed, goes to both.
        app.run("ui.blendOptions", json!({})).unwrap();
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(both(&app), ((BlendSpacing::Steps(6), path), (BlendSpacing::Steps(6), path)));
        // OK without changes changes nothing and records no undo step.
        let depth = app.session.doc().unwrap().history.undo.len();
        app.run("ui.blendOptions", json!({})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), depth);
    }

    #[test]
    fn with_nothing_selected_it_sets_what_new_blends_start_with() {
        let mut app = app();
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("ui.blendOptions", json!({})).unwrap();
        assert_eq!(fields(&app).text("__target"), Some("defaults"));
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        set(&app, "orientation", json!("path"));
        frame(&mut app);
        confirm(&mut app);
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let id = app.run("object.blend.make", json!({})).unwrap()["id"].as_u64().unwrap();
        let s = spec(&app, id);
        assert_eq!((s.spacing, s.orientation), (BlendSpacing::Steps(7), BlendOrientation::AlignToPath));
    }

    #[test]
    fn blend_step_count_keeps_a_live_keyboard_edit() {
        use craft::ui::testing::Fixture;
        use std::cell::RefCell;
        use std::rc::Rc;

        let (mut app, blend) = app_with_smooth_blend();
        app.run("object.blend.options", json!({"id": blend, "spacing": "steps", "steps": 7})).unwrap();
        let app = Rc::new(RefCell::new(app));
        let shown = app.clone();
        let mut fixture = Fixture::new(move |ui| {
            let mut app = shown.borrow_mut();
            let dialogs = app.dialogs().unwrap();
            dialogs.with(|host| host.run(ui));
            super::super::host::pump(&mut app, ui.ctx());
        });
        fixture.room(egui::vec2(880.0, 720.0));
        {
            let mut app = app.borrow_mut();
            *app.ui_ctx_mut() = Some(fixture.ctx().clone());
            open(&mut app).unwrap();
        }
        fixture.settle();
        assert_eq!(fields(&app.borrow()).int("steps"), Some(7), "the dialog opens with the blend's existing step count");
        let steps = fixture.by_label("Steps").expect("the enabled Steps field");
        fixture.click(&steps).key(egui::Key::A, egui::Modifiers::COMMAND).type_text("9").key(egui::Key::Tab, egui::Modifiers::NONE).settle();
        {
            let mut app = app.borrow_mut();
            assert_eq!(fields(&app).int("steps"), Some(9), "the hosted form keeps its keyboard edit");
            confirm(&mut app);
            assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(9));
        }
    }

    #[test]
    fn deselect_after_blend_preview_stays_in_effect() {
        let (mut app, blend) = app_with_smooth_blend();
        let undo = app.session.active().unwrap().history.undo.len();
        let defaults = app.session.prefs.blend_options;
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        app.run("select.none", json!({})).unwrap();
        frame(&mut app);
        assert!(app.session.active().unwrap().selection.objects.is_empty(), "rolling back the preview preserves Deselect");
        frame(&mut app);
        assert!(!app.session.in_interaction());
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
        confirm(&mut app);
        assert!(is_open(&app), "OK waits for a selected blend");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.session.prefs.blend_options, defaults);

        app.run("select.set", json!({"ids": [blend]})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    #[test]
    fn cancel_keeps_a_selection_made_after_blend_preview() {
        let (mut app, blend) = app_with_smooth_blend();
        let path = app.run("shape.rectangle", json!({"x": 90, "y": 90, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [blend]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::Steps(7));

        app.run("select.set", json!({"ids": [path]})).unwrap();
        cancel(&mut app);
        assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(path)]);
        assert_eq!(spec(&app, blend).spacing, BlendSpacing::SmoothColor);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(!app.session.in_interaction());
    }

    #[test]
    fn blend_options_do_not_transfer_to_another_blend_in_the_same_drawing() {
        let (mut app, original) = app_with_smooth_blend();
        let ends = [35, 235].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 120, "width": 20, "height": 20})).unwrap()["id"].clone());
        app.run("select.set", json!({"ids": ends})).unwrap();
        let other = app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();

        open(&mut app).unwrap();
        set(&app, "spacing", json!("steps"));
        set(&app, "steps", json!(7));
        frame(&mut app);
        assert_eq!(spec(&app, original).spacing, BlendSpacing::Steps(7));

        app.run("select.set", json!({"ids": [other]})).unwrap();
        frame(&mut app);
        frame(&mut app);
        assert_eq!(spec(&app, original).spacing, BlendSpacing::SmoothColor);
        assert_eq!(spec(&app, other).spacing, BlendSpacing::SmoothColor, "the old form does not preview another blend");
        assert!(!app.session.in_interaction());
        confirm(&mut app);
        assert!(is_open(&app), "OK waits for the blends that opened the form");
        assert_eq!(app.session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(other)]);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

        app.run("select.set", json!({"ids": [original]})).unwrap();
        frame(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(spec(&app, original).spacing, BlendSpacing::Steps(7));
        assert_eq!(spec(&app, other).spacing, BlendSpacing::SmoothColor);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }
}
