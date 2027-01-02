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

    /// The `onArt` that the first effect of `node` stores.
    fn on_art(app: &VectorcraftApp, node: u64) -> Option<bool> {
        params(app, node).get("onArt").and_then(Value::as_bool)
    }

    /// What the open dialog's Apply to Fills and Strokes box shows; none without the box.
    fn on_art_box(app: &VectorcraftApp) -> Option<bool> {
        fields(app, id(app)).bool("onArt")
    }

    /// The dialog of a new Scribble or Convert to Shape has the Apply to Fills and Strokes box, on, for a path. OK
    /// applies the effect with the option as the box shows it. The dialog of Last Effect opens with the option that
    /// was applied.
    #[test]
    fn a_new_effects_dialog_has_the_on_art_box_where_the_target_takes_it() {
        for effect in ["stylize.scribble", "convertToShape.ellipse"] {
            let mut app = app();
            let on = rect(&mut app, 10);
            app.run("effect.dialog", json!({"effect": effect})).unwrap();
            assert_eq!(on_art_box(&app), Some(true), "{effect}");
            ok(&mut app);
            assert_eq!(on_art(&app, on), Some(true), "{effect}");

            let off = rect(&mut app, 80);
            app.run("effect.dialog", json!({"effect": effect})).unwrap();
            set(&mut app, "onArt", json!(false));
            ok(&mut app);
            assert_eq!(on_art(&app, off), Some(false), "{effect}");

            let again = rect(&mut app, 120);
            app.run("effect.last", json!({})).unwrap();
            assert_eq!(on_art_box(&app), Some(false), "{effect}");
            set(&mut app, "onArt", json!(true));
            ok(&mut app);
            assert_eq!(on_art(&app, again), Some(true), "{effect}");
        }
    }

    /// With a path and a group selected, the dialog of a new effect has no Apply to Fills and Strokes box. The path's
    /// effect has the option on from the Effect menu, and as it was last applied from Last Effect.
    #[test]
    fn a_new_effects_dialog_for_a_path_and_a_group_has_no_on_art_box() {
        let effect = "stylize.scribble";
        for (command, last, want) in [
            ("effect.dialog", json!({"onArt": false}), true),
            ("effect.last", json!({"onArt": false}), false),
            ("effect.last", json!({"onArt": true}), true),
        ] {
            let mut app = app();
            let (path, member) = (rect(&mut app, 10), rect(&mut app, 80));
            let group = app.run("object.group", json!({"ids": [member]})).unwrap()["id"].as_u64().unwrap();
            app.run("select.set", json!({"ids": [path, group]})).unwrap();
            app.last_effect = Some((effect.into(), last.clone()));
            app.run(command, json!({"effect": effect})).unwrap();
            assert_eq!(on_art_box(&app), None, "{command} {last}");
            ok(&mut app);
            assert_eq!(on_art(&app, path), Some(want), "{command} {last}");
            assert_ne!(on_art(&app, group), Some(true), "{command} {last}");
        }
    }

    /// The dialog of an applied effect shows the option off when the effect is saved without it, and OK changes that
    /// value alone. It has no box for a path and a group that share the effect, or for two paths that differ in the
    /// option.
    #[test]
    fn an_applied_effects_dialog_edits_its_on_art() {
        let effect = "convertToShape.ellipse";
        let mut app = app();
        let (a, b, member) = (rect(&mut app, 10), rect(&mut app, 80), rect(&mut app, 140));
        let group = app.run("object.group", json!({"ids": [member]})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"ids": [a, b, group], "effect": effect, "item": null, "defaultOnArt": false})).unwrap();
        let before = params(&app, a);
        let edit = |app: &mut VectorcraftApp, ids: Value| {
            app.run("select.set", json!({"ids": ids})).unwrap();
            app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null, "aligned": true})).unwrap();
        };
        edit(&mut app, json!([a]));
        assert_eq!(on_art_box(&app), Some(false));
        set(&mut app, "onArt", json!(true));
        ok(&mut app);
        let mut want = before;
        want["onArt"] = json!(true);
        assert_eq!(params(&app, a), want);

        for ids in [json!([b, group]), json!([a, b])] {
            edit(&mut app, ids.clone());
            assert_eq!(on_art_box(&app), None, "{ids}");
        }
        // OK of the dialog without the box keeps each path's own option.
        set(&mut app, "extraW", json!(5));
        ok(&mut app);
        for (path, option) in [(a, Some(true)), (b, None)] {
            assert_eq!((params(&app, path)["extraW"].as_f64(), on_art(&app, path)), (Some(5.0), option));
        }
    }

    /// In a drawing whose working space is wider than sRGB, the color row shows the color that the effect draws. An edit
    /// of another row keeps the stored color, and a picked color is stored in the numbers that show as it. Last Effect
    /// shows and applies the last color the same way.
    #[test]
    fn a_color_row_shows_and_keeps_the_color_that_the_effect_draws() {
        use vectorcraft_color::{cms, value::color_value};

        if !crate::testing::in_own_process("dialogs::effect::tests::a_color_row_shows_and_keeps_the_color_that_the_effect_draws") {
            return;
        }
        let (effect, stored) = ("stylize.outerGlow", json!("#2a7b9d"));
        let drawn = |color: &Value| {
            let [r, g, b, _] = color_value(color).expect("a color").to_rgba8(1.0);
            [r, g, b]
        };
        let shown = |app: &VectorcraftApp| fields(app, id(app)).color("color").expect("a color row").map(|v| (v * 255.0).round() as u8);
        let mut app = app();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        assert_ne!(drawn(&stored), [0x2a, 0x7b, 0x9d], "the stored numbers are not the numbers of the color on screen");
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": {"color": stored}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();

        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        assert_eq!(shown(&app), drawn(&stored));
        set(&mut app, "opacity", json!(40));
        ok(&mut app);
        let edited = params(&app, node);
        assert_eq!((edited["opacity"].as_f64(), &edited["color"]), (Some(40.0), &stored));

        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        set(&mut app, "color", json!([0.2, 0.4, 0.6]));
        ok(&mut app);
        assert_eq!(drawn(&params(&app, node)["color"]), [0x33, 0x66, 0x99], "the effect draws the picked color");

        let other = rect(&mut app, 120);
        app.last_effect = Some((effect.into(), json!({"color": stored})));
        app.run("effect.last", json!({})).unwrap();
        assert_eq!(shown(&app), drawn(&stored));
        set(&mut app, "opacity", json!(30));
        ok(&mut app);
        let applied = params(&app, other);
        assert_eq!((applied["opacity"].as_f64(), &applied["color"]), (Some(30.0), &stored), "Last Effect applies the last color");
    }

    /// OK keeps a color that nobody edits, also when the drawing got another RGB profile while the dialog was open.
    #[test]
    fn a_new_rgb_profile_under_the_dialog_keeps_an_unedited_color() {
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::effect::tests::a_new_rgb_profile_under_the_dialog_keeps_an_unedited_color") {
            return;
        }
        let (effect, stored) = ("stylize.outerGlow", json!("#2a7b9d"));
        let mut app = app();
        app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": {"color": stored}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
        effect_frame(&mut app);
        set(&mut app, "opacity", json!(40));
        ok(&mut app);
        let edited = params(&app, node);
        assert_eq!((edited["opacity"].as_f64(), &edited["color"]), (Some(40.0), &stored));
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

    /// A new effect goes to the fill that `item` names in each selected object. With `aligned: true`, it goes to that
    /// fill of the first object and to the fills equal to it, and not to one in another color. Add New, answered to the
    /// question about an effect that is there already, adds it to the same fills.
    #[test]
    fn a_new_effect_leaves_an_unequal_row_alone_only_with_aligned() {
        for (aligned, asked) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut app = app();
            let [recolored, equal, first] = [10, 80, 140].map(|x| rect(&mut app, x));
            app.run("paint.setFill", json!({"ids": [recolored], "color": "#336699"})).unwrap();
            if asked {
                app.run("effect.apply", json!({"ids": [first, equal, recolored], "effect": "blur.gaussian", "item": 0})).unwrap();
            }
            app.run("select.set", json!({"ids": [first, equal, recolored]})).unwrap();
            let mut p = json!({"effect": "blur.gaussian", "item": 0});
            if aligned {
                p["aligned"] = json!(true);
            }
            let opened = app.run("effect.dialog", p).unwrap();
            if asked {
                assert_eq!(opened, json!({"pending": "effectExists"}));
                let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
                app.dialogs().unwrap().with(|h| {
                    h.set_json_field(&ctx, question, "choice", json!("alternate")).unwrap();
                    assert!(h.confirm_by_id(&ctx, question));
                });
                effect_frame(&mut app);
            }
            ok(&mut app);
            let added = [first, equal, recolored].map(|node| effects_of(&app, node, Some(0)).len() - usize::from(asked));
            assert_eq!(added, [1, 1, usize::from(!aligned)], "aligned {aligned}, asked {asked}");
        }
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

    /// The effect dialog is modal, and the control port still runs commands under it. The dialog of a Roughen, opened
    /// from its Appearance row, does not write into a Zig Zag that took the Roughen's place meanwhile: OK is refused.
    #[test]
    fn ok_leaves_an_effect_of_another_kind_that_replaced_the_dialogs_effect_alone() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        let ctx = app.ui_ctx().clone().unwrap();
        for (command, params) in [
            ("effect.remove", json!({"ids": [node], "index": 0, "item": null})),
            ("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})),
        ] {
            let (req, _) = craft::automation::ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
            let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &req) else { panic!("{command} answers at once") };
            assert_eq!(reply["ok"], true, "{command} runs under the dialog: {reply}");
        }
        let (zig_zag, history) = (effects_of(&app, node, None), steps(&app));
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "Roughen's dialog changed the Zig Zag that replaced the Roughen");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
        assert_eq!(steps(&app), history);
    }

    /// The same from the Effect menu (no `index`, the question answered Edit): a Gaussian Blur's dialog does not set the
    /// radius of a Feather that took the blur's place.
    #[test]
    fn ok_from_the_effect_menu_leaves_a_replacement_of_another_kind_alone() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": "blur.gaussian", "item": null, "params": {"radius": 4}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        edit_from_the_menu(&mut app, "blur.gaussian");
        replace_first_effect(&mut app, node, "stylize.feather", json!({"radius": 3}));
        let feather = effects_of(&app, node, None);
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), feather, "Gaussian Blur's dialog changed the Feather that replaced the blur");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// Undo while the dialog is open (the control port's `undo`) can put another effect at the dialog's index: the
    /// Roughen was applied after a Zig Zag was removed, and two undos bring the Zig Zag back.
    #[test]
    fn ok_after_undo_leaves_the_effect_undo_brought_back_alone() {
        // With the dialog previewing, Undo cancels the preview first and then takes a step back.
        for previewing in [false, true] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})).unwrap();
            let zig_zag = effects_of(&app, node, None);
            replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 5, "detail": 3}));
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
            set(&mut app, "size", json!(20));
            set(&mut app, "preview", json!(previewing));
            effect_frame(&mut app);
            assert_eq!(app.session.in_interaction(), previewing);
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(effects_of(&app, node, None), zig_zag, "previewing {previewing}: two undos bring the Zig Zag back");
            effect_frame(&mut app);
            ok(&mut app);
            assert_eq!(effects_of(&app, node, None), zig_zag, "previewing {previewing}: Roughen's dialog changed the Zig Zag that Undo brought back");
            assert!(asks_to_reopen(&app), "previewing {previewing}: {}", app.ui.status);
        }
    }

    /// Only what the drawing has at OK counts: a replacement that Undo took back leaves the effect the dialog read, and
    /// OK edits it.
    #[test]
    fn ok_edits_the_effect_after_a_replacement_was_undone() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        app.run("edit.undo", json!({})).unwrap();
        app.run("edit.undo", json!({})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "{}", app.ui.status);
    }

    /// A Roughen replaced by a Roughen with other settings is not the one the dialog shows either: OK does not mix the
    /// row the user changed into settings the dialog never showed.
    #[test]
    fn ok_does_not_mix_the_dialogs_values_into_a_replacement_of_the_same_kind() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 9, "detail": 12}));
        let replacement = params(&app, node);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node), replacement, "OK stored a Roughen the dialog never showed");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// An OK that changes no row sends nothing. Over a replacement it still says so, in place of closing as if the
    /// effect had the values on show.
    #[test]
    fn an_unchanged_ok_does_not_close_quietly_over_a_replacement() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, "distort.roughen", json!({"size": 9, "detail": 12}));
        ok(&mut app);
        assert!(asks_to_reopen(&app), "OK closed without saying the effect is not the one shown");
    }

    /// While the dialog previews, its own edit of the effect is on show and the effect it read is the confirmed one: OK
    /// is not refused over its own preview. A command run meanwhile runs inside the preview, which OK replaces.
    #[test]
    fn ok_with_preview_on_leaves_a_replacement_of_another_kind_alone() {
        let mut app = app();
        let node = roughened(&mut app);
        let history = steps(&app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        set(&mut app, "size", json!(20));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert_eq!(params(&app, node)["size"], 20.0, "the preview shows the dialog's size");
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        effect_frame(&mut app);
        ok(&mut app);
        assert!(app.effect_dialog_id().is_none(), "OK was refused over the dialog's own preview: {}", app.ui.status);
        let after = effects_of(&app, node, None);
        assert_eq!((after[0].id.as_str(), after[0].params["size"].as_f64(), after.len()), ("distort.roughen", Some(20.0), 1));
        assert_eq!(steps(&app), history + 1);
    }

    /// An effect or an object that is gone refuses OK with the same request to reopen, and a changed selection does not
    /// move the edit: the dialog edits the object it opened on.
    #[test]
    fn what_ok_does_when_the_effect_object_or_selection_is_gone() {
        // The effect removed, in a dialog opened from an Appearance row and in one opened from the Effect menu.
        for from_menu in [false, true] {
            let mut app = app();
            let node = roughened(&mut app);
            if from_menu {
                edit_from_the_menu(&mut app, "distort.roughen");
            } else {
                app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
            }
            app.run("effect.remove", json!({"ids": [node], "index": 0, "item": null})).unwrap();
            set(&mut app, "size", json!(20));
            ok(&mut app);
            assert!(asks_to_reopen(&app), "from the menu {from_menu}: {}", app.ui.status);
            assert!(effects_of(&app, node, None).is_empty());
        }

        // The object deleted.
        let mut app = self::app();
        roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("edit.clear", json!({})).unwrap();
        let history = steps(&app);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
        assert_eq!(steps(&app), history);

        // The selection changed to another object that has a Roughen too.
        let mut app = self::app();
        let node = roughened(&mut app);
        let other = rect(&mut app, 80);
        app.run("effect.apply", json!({"ids": [other], "effect": "distort.roughen", "item": null, "params": {"size": 6, "detail": 8}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("select.set", json!({"ids": [other]})).unwrap();
        let untouched = params(&app, other);
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "the object the dialog opened on is edited");
        assert_eq!(params(&app, other), untouched, "the newly selected object is left alone");
    }

    /// The Edit or Add New question is part of the opening: an effect replaced while it is up is not the one the question
    /// was about, and Edit opens no dialog on what took its place. An object deleted meanwhile opens none either.
    #[test]
    fn edit_answered_after_the_effect_was_replaced_opens_no_dialog_on_the_replacement() {
        for delete in [false, true] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": "blur.gaussian", "item": null, "params": {"radius": 4}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian"})).unwrap(), json!({"pending": "effectExists"}));
            if delete {
                app.run("edit.clear", json!({})).unwrap();
            } else {
                replace_first_effect(&mut app, node, "stylize.feather", json!({"radius": 3}));
            }
            let before = app.session.active().unwrap().doc.clone();
            let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
            app.dialogs().unwrap().with(|h| {
                h.set_json_field(&ctx, question, "choice", json!("proceed")).unwrap();
                assert!(h.confirm_by_id(&ctx, question));
            });
            effect_frame(&mut app);
            assert!(app.effect_dialog_id().is_none(), "delete {delete}: Edit opened a dialog on an effect that is gone");
            assert!(app.dialogs().unwrap().with(|h| h.is_empty()), "delete {delete}: a dialog is still open");
            assert!(app.ui.status.contains("Reopen this dialog"), "delete {delete}: {}", app.ui.status);
            assert!(app.session.active().unwrap().doc == before, "delete {delete}: Edit reached what replaced the Gaussian Blur");
        }
    }

    /// A dialog opened on an effect that only another dialog's preview shows reads its rows from that preview, which
    /// opening it cancels: the confirmed drawing has a Zig Zag at that place, and OK leaves it alone.
    #[test]
    fn ok_leaves_the_confirmed_effect_alone_after_opening_on_an_effect_of_a_canceled_preview() {
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": "distort.zigZag", "item": null, "params": {"size": 7}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        let zig_zag = effects_of(&app, node, None);
        // A new Roughen previews after the Zig Zag, and a command inside the preview moves it to the front.
        assert_eq!(app.run("effect.dialog", json!({"effect": "distort.roughen"})).unwrap(), Value::Null);
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        app.run("effect.move", json!({"ids": [node], "from": 1, "to": 0, "fromItem": null})).unwrap();
        assert_eq!(effects_of(&app, node, None)[0].id, "distort.roughen", "the preview shows the Roughen first");
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        assert_eq!(effects_of(&app, node, None), zig_zag, "opening the second dialog cancels the first one's preview");
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "the dialog of a Roughen that is gone changed the Zig Zag");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// The place of the first fill in the paint order of `node`.
    fn fill_of(app: &VectorcraftApp, node: u64) -> usize {
        let items = &app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.items;
        items.iter().position(|item| matches!(item, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap()
    }

    /// An edit of a fill's effect finds the equal fill in each other object, and with `itemFallback` the fill at the same
    /// place when there is no equal one. A fill that stops being equal while the dialog is open (its opacity changed)
    /// would send the edit to another fill's Gaussian Blur: OK is refused.
    #[test]
    fn ok_does_not_fall_back_to_another_fill_after_the_matching_fill_changed() {
        let mut app = app();
        let (a, b) = (rect(&mut app, 10), rect(&mut app, 80));
        let fill = fill_of(&app, a);
        app.run("effect.apply", json!({"ids": [a], "effect": "blur.gaussian", "item": fill, "params": {"radius": 4}})).unwrap();
        // The second object has a fill with another blur at that place, and above it a fill equal to the first object's.
        app.run("appearance.duplicateItem", json!({"ids": [b], "index": fill})).unwrap();
        app.run("effect.apply", json!({"ids": [b], "effect": "blur.gaussian", "item": fill, "params": {"radius": 8}})).unwrap();
        app.run("effect.apply", json!({"ids": [b], "effect": "blur.gaussian", "item": fill + 1, "params": {"radius": 4}})).unwrap();
        app.run("select.set", json!({"ids": [b, a]})).unwrap();
        assert_eq!(app.run("effect.dialog", json!({"effect": "blur.gaussian", "item": fill})).unwrap(), json!({"pending": "effectExists"}));
        let (ctx, question) = (app.ui_ctx().clone().unwrap(), id(&app));
        app.dialogs().unwrap().with(|h| assert!(h.confirm_by_id(&ctx, question)));
        effect_frame(&mut app);
        app.run("appearance.setItem", json!({"ids": [b], "index": fill + 1, "opacity": 50})).unwrap();
        let other = effects_of(&app, b, Some(fill));
        set(&mut app, "radius", json!(12));
        ok(&mut app);
        assert_eq!(effects_of(&app, b, Some(fill)), other, "the edit went to the blur of another fill");
        assert!(asks_to_reopen(&app), "{}", app.ui.status);
    }

    /// An edit of an object's own effect does not look at its fills and strokes: a fill added while the dialog is open
    /// leaves the Roughen as the dialog read it, and OK edits it.
    #[test]
    fn ok_edits_an_objects_effect_after_a_fill_was_added_to_the_object() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        app.run("appearance.addFill", json!({"ids": [node]})).unwrap();
        set(&mut app, "size", json!(20));
        ok(&mut app);
        assert_eq!(params(&app, node)["size"].as_f64(), Some(20.0), "{}", app.ui.status);
    }

    /// Preview turned on after the effect was replaced previews nothing: the canvas does not show the dialog's value on
    /// the effect OK will refuse to edit.
    #[test]
    fn preview_turned_on_after_a_replacement_shows_nothing_on_the_replacement() {
        let mut app = app();
        let node = roughened(&mut app);
        app.run("effect.dialog", json!({"effect": "distort.roughen", "index": 0, "item": null})).unwrap();
        set(&mut app, "preview", json!(false));
        effect_frame(&mut app);
        replace_first_effect(&mut app, node, "distort.zigZag", json!({"size": 7}));
        let zig_zag = effects_of(&app, node, None);
        set(&mut app, "size", json!(20));
        set(&mut app, "preview", json!(true));
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), zig_zag, "the preview shows the Roughen's size on the Zig Zag");
        assert!(!app.session.in_interaction());
    }

    /// The 3D dialog sends every one of its rows, so it would overwrite an Extrude that replaced the one it shows: its
    /// OK is refused as the effect dialog's is, and the dialog stays open.
    #[test]
    fn ok_of_the_3d_dialog_leaves_a_3d_effect_that_replaced_its_effect_alone() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        let mut app = app();
        let node = rect(&mut app, 10);
        app.run("effect.apply", json!({"ids": [node], "effect": extrude, "item": null, "params": {"rotationX": 12}})).unwrap();
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.dialog", json!({"effect": extrude, "index": 0, "item": null})).unwrap();
        replace_first_effect(&mut app, node, extrude, json!({"rotationX": 40, "rotationY": 30}));
        let (replacement, history) = (effects_of(&app, node, None), steps(&app));
        let ctx = app.ui_ctx().clone().unwrap();
        let turned = super::super::three_d::with_fields(&mut app, |d| (d.id(), d.set_json_field(&ctx, "rotationX", json!(25))));
        let (dialog, Ok(())) = turned.expect("the 3D dialog is open") else { panic!("the 3D dialog refused the angle") };
        // A frame before OK, where the dialog would preview its angle, shows nothing on the replacement.
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), replacement, "the 3D dialog previews its angle on the Extrude that replaced its own");
        assert!(!app.session.in_interaction(), "the 3D dialog holds a preview on the replacement");
        // The 3D dialog holds its OK until the next frame, which runs it.
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
        effect_frame(&mut app);
        assert_eq!(effects_of(&app, node, None), replacement, "the 3D dialog overwrote the Extrude that replaced its own");
        assert_eq!(steps(&app), history);
        let held = app.dialogs().unwrap().with(|h| h.held_state(dialog));
        assert!(matches!(&held, Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog")), "{held:?}");
    }

    /// The control port's confirm of an edit whose effect was replaced fails with the request to reopen, also after a
    /// frame has run on the changed effects and with no field changed.
    #[test]
    fn a_control_confirm_after_the_effect_was_replaced_replies_the_request_to_reopen() {
        let extrude = vectorcraft_effects::EXTRUDE;
        for (effect, was, replacement) in [
            ("distort.roughen", json!({"size": 5}), json!({"size": 9})),
            (extrude, json!({"rotationX": 12}), json!({"rotationX": 40, "rotationY": 30})),
        ] {
            for frames in [0, 1] {
                let mut app = app();
                let node = rect(&mut app, 10);
                app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": null, "params": was})).unwrap();
                app.run("select.set", json!({"ids": [node]})).unwrap();
                app.run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                replace_first_effect(&mut app, node, effect, replacement.clone());
                let (replaced, history) = (effects_of(&app, node, None), steps(&app));
                for _ in 0..frames {
                    effect_frame(&mut app);
                }
                let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
                let at = format!("{effect} after {frames} frames");
                assert!(r["ok"] == false && r["error"].as_str().is_some_and(|e| e.contains("Reopen this dialog")), "{at}: {r}");
                assert_eq!(effects_of(&app, node, None), replaced, "{at}");
                assert_eq!(steps(&app), history, "{at}");
                assert!(!app.dialogs().unwrap().with(|h| h.is_empty()), "{at}: the dialog closed");
            }
        }
    }

    /// A replacement that was undone before OK refuses nothing, also when a frame ran on the replacement and the
    /// confirm comes before the next frame, alone or as a set's `action`. Preview is off: with it on, the replacement
    /// would run inside the preview and undo would change the confirmed drawing.
    #[test]
    fn a_control_confirm_of_the_3d_dialog_after_a_replacement_was_undone_is_taken() {
        use craft::ui::dialog::StackDialog as _;

        let extrude = vectorcraft_effects::EXTRUDE;
        for (method, params) in [("ui.dialog.confirm", json!({})), ("ui.dialog.set", json!({"action": "confirm"}))] {
            let mut app = app();
            let node = rect(&mut app, 10);
            app.run("effect.apply", json!({"ids": [node], "effect": extrude, "item": null, "params": {"rotationX": 12}})).unwrap();
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.dialog", json!({"effect": extrude, "index": 0, "item": null})).unwrap();
            let ctx = app.ui_ctx().clone().unwrap();
            super::super::three_d::with_fields(&mut app, |d| d.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
            effect_frame(&mut app);
            replace_first_effect(&mut app, node, extrude, json!({"rotationX": 40, "rotationY": 30}));
            effect_frame(&mut app);
            app.run("edit.undo", json!({})).unwrap();
            app.run("edit.undo", json!({})).unwrap();
            let r = crate::testing::control_reply(&mut app, method, params);
            assert_eq!(r["ok"], true, "{method}: {r}");
        }
    }
}
