use craft::ui::{
    dialog::DialogId,
    patterns::form_dialogs::{DialogFields, HostedParamDialog},
};
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::open_effect_dialog as open;

mod tests {
    use super::*;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/effect/tests.rs");

    /// A new Vector Halftone effect opens with the values its last applied OK confirmed, a hidden
    /// row's included, and OK applies them; Cancel keeps nothing, and editing an applied effect
    /// shows that effect's own values and keeps nothing either (#11930).
    #[test]
    fn a_new_halftone_effect_opens_with_the_last_applied_values() {
        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        let mut app = app();
        rect(&mut app, 10);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(20.0), "the first dialog opens at the default");
        set(&mut app, "frequency", json!(33));
        set(&mut app, "shape", json!("diamond"));
        set(&mut app, "color", json!([1.0, 0.0, 0.0]));
        // Dot Color from Art hides the Color row; its value is still kept.
        set(&mut app, "fromArt", json!(true));
        ok(&mut app);
        assert!(app.effect_dialog_id().is_none(), "OK applied the effect");

        rect(&mut app, 80);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        let shown = fields(&app, id(&app));
        assert_eq!((shown.number("frequency"), shown.text("shape"), shown.bool("fromArt")), (Some(33.0), Some("diamond"), Some(true)));
        set(&mut app, "frequency", json!(50));
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        super::super::host::pump(&mut app, &ctx);

        let edited = rect(&mut app, 140);
        app.run("effect.apply", json!({"ids": [edited], "effect": effect, "item": null, "params": {"frequency": 12}})).unwrap();
        app.run("select.set", json!({"ids": [edited]})).unwrap();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        let shown = fields(&app, id(&app));
        assert_eq!((shown.number("frequency"), shown.text("shape")), (Some(12.0), Some("circle")), "an edit shows the applied effect's values");
        set(&mut app, "frequency", json!(14));
        ok(&mut app);
        assert_eq!(params(&app, edited)["frequency"].as_f64(), Some(14.0), "OK applied the edit");

        let last = rect(&mut app, 20);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(33.0), "Cancel and an edit's OK keep the last applied values");
        set(&mut app, "fromArt", json!(false));
        ok(&mut app);
        let applied = params(&app, last);
        assert_eq!(
            (applied["frequency"].as_f64(), applied["shape"].as_str(), applied["color"].as_str()),
            (Some(33.0), Some("diamond"), Some("#ff0000")),
            "OK applies the remembered values, the hidden Color included: {applied}"
        );
    }

    /// A new Vector Halftone effect whose OK fails keeps the values of the last OK that applied,
    /// the hidden Color included (#11930).
    #[test]
    fn a_failed_halftone_ok_keeps_the_last_applied_values() {
        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        let mut app = app();
        rect(&mut app, 10);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        set(&mut app, "frequency", json!(33));
        set(&mut app, "color", json!([1.0, 0.0, 0.0]));
        set(&mut app, "fromArt", json!(true));
        ok(&mut app);
        assert!(app.effect_dialog_id().is_none(), "OK applied the effect");

        rect(&mut app, 80);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        set(&mut app, "frequency", json!(50));
        app.run("select.none", json!({})).unwrap();
        ok(&mut app);
        assert!(app.effect_dialog_id().is_some(), "OK with nothing selected fails and the dialog stays open");
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog)));
        super::super::host::pump(&mut app, &ctx);

        let last = rect(&mut app, 140);
        app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        assert_eq!(number(&mut app, "frequency"), Some(33.0), "the failed OK kept the last applied values");
        set(&mut app, "fromArt", json!(false));
        ok(&mut app);
        assert_eq!(params(&app, last)["color"].as_str(), Some("#ff0000"), "the hidden Color is kept too");
    }

    #[test]
    fn effect_dialog_rejects_non_boolean_alignment_before_opening() {
        for aligned in [json!("true"), json!(1), json!([]), json!({}), Value::Null] {
            let mut app = app();
            rect(&mut app, 10);
            let before = app.session.active().unwrap().doc.clone();
            let undo = steps(&app);
            let error = app.run("effect.dialog", json!({"effect": "distort.roughen", "aligned": aligned})).unwrap_err();
            assert!(error.contains("aligned"), "{error}");
            assert!(app.effect_dialog_id().is_none(), "an invalid request must not open a dialog");
            assert_eq!(app.session.active().unwrap().doc, before);
            assert_eq!(steps(&app), undo);
        }
    }

    /// An applied effect's dialog opened on a shared row of a mixed selection (`aligned`) edits
    /// each object's own copy on OK: the row changed is sent, every other value stays as stored.
    #[test]
    fn a_shared_rows_dialog_edits_each_objects_copy() {
        let mut app = app();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 80));
        for (node, detail) in [(a, 3), (b, 8)] {
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.roughen", "item": null, "params": {"size": 5, "detail": detail}}))
                .unwrap();
        }
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null, "aligned": true})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        let (pa, pb) = (params(&app, a), params(&app, b));
        assert_eq!((pa["size"].as_f64(), pb["size"].as_f64()), (Some(20.0), Some(20.0)));
        assert_eq!((pa["detail"].as_f64(), pb["detail"].as_f64()), (Some(3.0), Some(8.0)), "each keeps its untouched value");
    }

    /// Chooses `effect` as the Effect menu does, with nothing but the effect's ID, and answers Edit to the question.
    fn edit_from_the_menu(app: &mut VectorcraftApp, effect: &str) {
        assert_eq!(app.run("effect.dialog", json!({"effect": effect})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(app));
        app.dialogs().unwrap().with(|h| {
            h.set_json_field(&ctx, question, "choice", json!("proceed")).unwrap();
            assert!(h.confirm_by_id(&ctx, question));
        });
        effect_frame(app);
    }

    /// The effects of `node`: its own, or those of its fill or stroke `item`.
    fn effects_of(app: &VectorcraftApp, node: u64, item: Option<usize>) -> Vec<vectorcraft_doc::Effect> {
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects_at(item).unwrap().clone()
    }

    /// Edit, answered to an effect chosen again from the Effect menu with several objects selected, changes the effect
    /// the dialog shows, the backmost object's, and the same effect of another object, which keeps the settings the
    /// dialog did not change. An object that has another effect at that index keeps it.
    #[test]
    fn edit_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        let mut app = app();
        let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        for (node, effect, params) in [
            (back, "distort.roughen", json!({"size": 5, "detail": 3})),
            (middle, "distort.zigZag", json!({"size": 7})),
            (front, "distort.roughen", json!({"size": 6, "detail": 8})),
        ] {
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
        }
        app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
        let (zig_zag, details) = (params(&app, middle), [back, front].map(|node| params(&app, node)["detail"].clone()));
        edit_from_the_menu(&mut app, "distort.roughen");
        assert_eq!(number(&mut app, "detail"), details[0].as_f64(), "the dialog shows the backmost object's Roughen");
        set(&mut app, "size", json!(20));
        ok(&mut app);
        let (b, f) = (params(&app, back), params(&app, front));
        assert_eq!((b["size"].as_f64(), f["size"].as_f64()), (Some(20.0), Some(20.0)), "both Roughens take the size");
        assert_eq!([b["detail"].clone(), f["detail"].clone()], details, "each keeps the setting the dialog did not change");
        assert_eq!(params(&app, middle), zig_zag, "a Zig Zag is not the Roughen the dialog showed");
    }

    /// An effect of a fill, looked for by naming the fill and no `index`, is edited like one found in the active row:
    /// in the same fill of an object where that fill has another colour, and not where it has another effect.
    #[test]
    fn edit_of_an_effect_found_in_a_named_row_leaves_another_objects_other_effect_alone() {
        let radius = |app: &VectorcraftApp, node: u64| effects_of(app, node, Some(0))[0].params["radius"].as_f64();
        let mut app = app();
        let [back, recoloured, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        app.run("paint.setFill", json!({"ids": [recoloured], "color": "#336699"})).unwrap();
        app.run("effect.apply", json!({"ids": [back], "effect": "blur.gaussian", "item": 0})).unwrap();
        app.run("effect.apply", json!({"ids": [recoloured], "effect": "blur.gaussian", "item": 0, "params": {"radius": 8}})).unwrap();
        app.run("effect.apply", json!({"ids": [front], "effect": "stylize.feather", "item": 0, "params": {"radius": 3}})).unwrap();
        app.run("select.set", json!({"ids": [front, recoloured, back]})).unwrap();
        let feather = effects_of(&app, front, Some(0));
        assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": 0})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!((radius(&app, back), radius(&app, recoloured)), (Some(12.0), Some(12.0)), "the fill in another colour has the Blur too");
        assert_eq!(effects_of(&app, front, Some(0)), feather, "a Feather is not the Gaussian Blur the dialog showed");
    }

    /// A caller that asks for `aligned` itself and names a row gets what it asked for: the row of the first selected
    /// object and the rows equal to it. The same fill in another colour is not that row, and its effect stays.
    #[test]
    fn an_aligned_dialog_for_a_named_row_leaves_an_unequal_row_alone() {
        let mut app = app();
        let [recoloured, first] = [10, 80].map(|x| rect(&mut app, x));
        app.run("paint.setFill", json!({"ids": [recoloured], "color": "#336699"})).unwrap();
        app.run("effect.apply", json!({"ids": [first], "effect": "blur.gaussian", "item": 0})).unwrap();
        app.run("effect.apply", json!({"ids": [recoloured], "effect": "blur.gaussian", "item": 0, "params": {"radius": 8}})).unwrap();
        app.run("select.set", json!({"ids": [first, recoloured]})).unwrap();
        let (edited, other) = (effects_of(&app, first, Some(0)), effects_of(&app, recoloured, Some(0)));
        let asked = app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": 0, "aligned": true})).unwrap();
        assert_eq!(asked, json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_ne!(effects_of(&app, first, Some(0)), edited);
        assert_eq!(effects_of(&app, recoloured, Some(0)), other, "a fill in another colour is not the row that was named");
    }

    /// Warp Options, opened from the Effect menu or for a named row, edits the Warp each object has at the index of
    /// the one it found, whatever its style, and not another effect that an object has there.
    #[test]
    fn warp_options_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        for item in [None, Some(0)] {
            let bend = |app: &VectorcraftApp, node: u64| effects_of(app, node, item)[0].params.get("bend").cloned();
            let mut app = app();
            let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
            for (node, effect) in [(back, "warp.arc"), (middle, "stylize.feather"), (front, "warp.flag")] {
                app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": item})).unwrap();
            }
            app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
            let (feather, before) = (effects_of(&app, middle, item), bend(&app, back));
            let mut p = json!({"effect": "warp.arc"});
            if let Some(item) = item {
                p["item"] = json!(item);
            }
            assert_eq!(app.run("effect.dialog", p).unwrap(), json!({"pending": "effectExists"}), "item {item:?}");
            let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
            app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
            effect_frame(&mut app);
            set(&mut app, "bend", json!(25));
            ok(&mut app);
            assert_ne!(bend(&app, back), before, "item {item:?}: the Arc is edited");
            assert_eq!(bend(&app, front), bend(&app, back), "item {item:?}: a Flag is a Warp too");
            assert_eq!(effects_of(&app, middle, item), feather, "item {item:?}: a Feather takes no Bend");
        }
    }

    /// A 3D effect has a dialog of its own, which is handed the same target: Edit from the Effect menu changes the
    /// Extrude the dialog shows and the same Extrude of another object, wherever it is in that object's list, and not
    /// another effect that an object has at the index of the one shown.
    #[test]
    fn edit_of_a_3d_effect_from_the_effect_menu_leaves_another_objects_other_effect_alone() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        let angle = |app: &VectorcraftApp, node: u64, index: usize| effects_of(app, node, None)[index].params["rotationX"].as_f64();
        let mut app = app();
        let [back, middle, front] = [10, 80, 140].map(|x| rect(&mut app, x));
        // The Extrude is first in the back object's list and second in the front object's.
        for (node, effect, params) in [
            (back, extrude, json!({"rotationX": 12})),
            (middle, "distort.zigZag", json!({"size": 7})),
            (front, "distort.zigZag", json!({"size": 9})),
            (front, extrude, json!({"rotationX": 12})),
        ] {
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": params})).unwrap();
        }
        app.run("select.set", json!({"ids": [front, middle, back]})).unwrap();
        let (zig_zags, was) = ([middle, front].map(|node| effects_of(&app, node, None)[0].clone()), angle(&app, front, 1));
        edit_from_the_menu(&mut app, extrude);
        let ctx = app.ui_ctx().clone().unwrap();
        let turned = super::super::three_d::with_fields(&mut app, |d| (d.id(), d.set_json_field(&ctx, "rotationX", json!(25))));
        let (dialog, Ok(())) = turned.expect("Edit opens the 3D dialog") else { panic!("the 3D dialog refused the angle") };
        // The 3D dialog holds its OK until the next frame, which runs it.
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
        effect_frame(&mut app);
        assert!(app.three_d_dialog().is_none(), "OK was not refused");
        assert_ne!(angle(&app, front, 1), was, "the other object's Extrude is edited");
        assert_eq!(angle(&app, front, 1), angle(&app, back, 0), "to the angle of the Extrude the dialog showed");
        assert_eq!([middle, front].map(|node| effects_of(&app, node, None)[0].clone()), zig_zags, "a Zig Zag is not that Extrude");
    }

    /// A Pathfinder effect opens with its own Pathfinder Options (or, saved without them, the
    /// values it evaluates with); OK with nothing changed records no step, a change one step.
    #[test]
    fn a_pathfinder_effect_opens_pathfinder_options_with_its_own_values() {
        let mut app = app();
        rect(&mut app, 10);
        rect(&mut app, 40);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": "pathfinder.add", "params": {"precision": 0.5}})).unwrap();
        let g = app.session.doc().unwrap().selection.objects[0];
        let open = |app: &mut VectorcraftApp| app.run("effect.dialog", json!({"effect": "pathfinder.add", "index": 0, "item": null})).unwrap();
        open(&mut app);
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert!(values.contains("removeRedundantPoints") && values.contains("removeUnpainted"));
        assert_eq!(values.number("precision"), Some(0.5));
        let before = steps(&app);
        ok(&mut app);
        assert_eq!(steps(&app), before, "OK with nothing changed records no step");
        open(&mut app);
        set(&mut app, "removeRedundantPoints", json!(true));
        ok(&mut app);
        assert_eq!(steps(&app), before + 1, "one step");
        assert_eq!(app.session.doc().unwrap().doc.node(g).unwrap().appearance.effects[0].params["removeRedundantPoints"], json!(true));
        // Saved without options, it opens with the values it evaluates with.
        app.session
            .edit("t", |d, _| {
                d.node_mut(g).unwrap().appearance.effects[0].params = json!({});
                Ok(())
            })
            .unwrap();
        open(&mut app);
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert_eq!(
            (values.number("precision"), values.bool("removeRedundantPoints"), values.bool("removeUnpainted")),
            (Some(0.01), Some(false), Some(false))
        );
        // A new Soft Mix takes the panel's options and shows Mixing Rate beside them.
        app.run("object.pathfinder.options", json!({"removeUnpainted": true})).unwrap();
        app.run("effect.dialog", json!({"effect": "pathfinder.softMix"})).unwrap();
        let dialog = id(&app);
        let values = fields(&app, dialog);
        assert!(values.contains("mixingRate") || values.contains("rate"), "Mixing Rate beside the options");
        assert_eq!(values.bool("removeUnpainted"), Some(true));
    }

    /// A Pathfinder effect whose precision Scale Strokes & Effects took past the range opens at
    /// the bound it evaluates at. OK with nothing changed or another option changed keeps the
    /// stored precision, and a precision that differs from the opened one replaces it; typing the
    /// bound itself is the opened value, so the stored one stays.
    #[test]
    fn a_pathfinder_precision_scaled_past_its_range_opens_at_the_bound_and_ok_keeps_it() {
        let mut app = app();
        rect(&mut app, 10);
        rect(&mut app, 40);
        app.run("select.all", json!({})).unwrap();
        app.run("effect.apply", json!({"effect": "pathfinder.add", "params": {"precision": 8}})).unwrap();
        let g = app.session.doc().unwrap().selection.objects[0];
        app.run("object.scale", json!({"sx": 200, "strokes": true})).unwrap();
        let stored = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(g).unwrap().appearance.effects[0].params.clone();
        assert_eq!(stored(&app)["precision"].as_f64(), Some(16.0));
        let open = |app: &mut VectorcraftApp| {
            app.run("effect.dialog", json!({"effect": "pathfinder.add", "index": 0, "item": null})).unwrap();
            assert_eq!(number(app, "precision"), Some(10.0));
        };
        open(&mut app);
        let before = steps(&app);
        ok(&mut app);
        assert_eq!((steps(&app), stored(&app)["precision"].as_f64()), (before, Some(16.0)), "OK with nothing changed");
        open(&mut app);
        set(&mut app, "removeRedundantPoints", json!(true));
        ok(&mut app);
        assert_eq!((stored(&app)["precision"].as_f64(), &stored(&app)["removeRedundantPoints"]), (Some(16.0), &json!(true)));
        open(&mut app);
        set(&mut app, "precision", json!(2.5));
        ok(&mut app);
        assert_eq!(stored(&app)["precision"].as_f64(), Some(2.5));
        app.run("object.scale", json!({"sx": 800, "strokes": true})).unwrap();
        assert_eq!(stored(&app)["precision"].as_f64(), Some(20.0));
        open(&mut app);
        set(&mut app, "precision", json!(10.0));
        ok(&mut app);
        assert_eq!(stored(&app)["precision"].as_f64(), Some(20.0), "the bound typed is the opened value, which is not sent");
    }

    fn standalone_effect_source(app: &mut VectorcraftApp) {
        app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap();
        set(app, "size", json!(16.0));
        set(app, "preview", json!(true));
    }

    #[test]
    fn standalone_effect_preview_stays_with_the_opening_drawing() {
        let mut app = app();
        let original = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        let other = app.session.active().unwrap().doc.clone();
        effect_frame(&mut app);
        assert!(app.session.active().unwrap().doc == other, "effect preview reached the other drawing");
        assert!(!app.session.in_interaction());
        app.run("document.activate", json!({"index": 0})).unwrap();
        effect_frame(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0, "preview resumes on the opening drawing");
    }

    #[test]
    fn standalone_effect_ok_can_be_retried_on_the_opening_drawing() {
        let mut app = app();
        let original = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        let before = app.session.active().unwrap().doc.clone();
        let history = steps(&app);
        ok(&mut app);
        assert!(app.session.active().unwrap().doc == before, "effect OK reached the other drawing");
        assert_eq!(steps(&app), history);
        app.run("document.activate", json!({"index": 0})).unwrap();
        let history = steps(&app);
        ok(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0);
        assert_eq!(steps(&app), history + 1);
    }

    #[test]
    fn standalone_effect_cancel_preserves_the_other_drawings_edit() {
        let mut app = app();
        rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        rect(&mut app, 80);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let (ctx, id) = (app.ui_ctx().clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        effect_frame(&mut app);
        assert!(app.session.in_interaction(), "effect Cancel ended the other drawing's edit");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn standalone_effect_cancel_preserves_a_replaced_preview_in_the_same_drawing() {
        let mut app = app();
        rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let (ctx, id) = (app.ui_ctx().clone().unwrap(), id(&app));
        assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
        effect_frame(&mut app);
        assert!(app.session.in_interaction(), "effect Cancel ended a different preview on the same interaction");
        assert!(app.session.active().unwrap().doc == before);
    }

    #[test]
    fn standalone_effect_replacement_keeps_its_own_preview() {
        let mut app = app();
        let node = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.zigZag"})).unwrap();
        set(&mut app, "size", json!(12.0));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert!(app.effect_dialog_id().is_some(), "a replaced dialog's Cancel removed the new opening");
        assert_eq!(params(&app, node)["size"], 12.0);
        ok(&mut app);
        assert_eq!(params(&app, node)["size"], 12.0);
    }

    #[test]
    fn a_new_graphics_context_rolls_back_the_old_effect_preview_and_keeps_the_new_opening() {
        let mut app = app();
        let node = rect(&mut app, 10);
        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert_eq!(params(&app, node)["size"], 16.0);
        let history = steps(&app);

        app.adopt_context(&crate::testing::ui_context());
        effect_frame(&mut app);
        assert!(!app.session.in_interaction(), "the old context's effect preview is still running");
        assert!(app.effect_dialog_id().is_none());
        assert!(app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects.is_empty());

        standalone_effect_source(&mut app);
        effect_frame(&mut app);
        assert!(app.effect_dialog_id().is_some(), "the old opening's Cancel removed the new opening");
        ok(&mut app);
        assert_eq!(params(&app, node)["size"], 16.0);
        assert_eq!(steps(&app), history + 1);
    }

    #[test]
    fn standalone_effect_ok_cannot_change_the_reloaded_drawing() {
        let mut app = app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let folder = vectorcraft_testkit::TempDir::new("effect-opening-revert");
        let path = folder.join("drawing.vectorcraft");
        let original = rect(&mut app, 10);
        app.run("file.saveAs", json!({"path": path})).unwrap();
        rect(&mut app, 80);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let source = app.session.active().unwrap();
        let (uid, generation) = (source.uid, source.reverts);
        standalone_effect_source(&mut app);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let reloaded = app.session.active().unwrap();
        assert_eq!(reloaded.uid, uid);
        assert_ne!(reloaded.reverts, generation);
        app.run("select.set", json!({"ids": [original]})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let history = steps(&app);
        ok(&mut app);
        assert!(app.session.active().unwrap().doc == before, "effect OK reached the reloaded drawing");
        assert_eq!(steps(&app), history);
        standalone_effect_source(&mut app);
        ok(&mut app);
        assert_eq!(params(&app, original)["size"], 16.0, "a fresh opening applies to the restored drawing");
    }
}
