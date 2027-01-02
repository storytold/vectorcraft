use craft::ui::runtime::env::Env;
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::dialogs::three_d::open};

pub(crate) use vectorcraft_ui_egui::testing::steps::dialogs::three_d::with_fields;

mod drawing_tests {
    use craft::ui::dialog::StackDialog as _;
    use serde_json::json;
    use vectorcraft_doc::NodeId;
    use vectorcraft_effects::EXTRUDE;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/drawing_tests.rs");

    #[test]
    fn three_d_ownership_preview_off_preserves_another_drawings_interaction() {
        let (mut app, _) = drawing();
        open_effect(&mut app, true);
        frame(&mut app);
        let other = second_drawing(&mut app);
        app.session.begin_interaction("Other drawing's edit").unwrap();
        app.session.preview("paint.setFill", &json!({"color": "#00aa00"})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let ctx = app.ui_ctx().clone().unwrap();
        with_fields(&mut app, |dialog| dialog.set_json_field(&ctx, "preview", json!(false))).unwrap().unwrap();
        frame(&mut app);
        assert!(app.session.in_interaction());
        assert!(app.session.active().unwrap().doc == before);
        assert!(applied(&app, other).is_empty());
    }
}

mod place_tests {
    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/place_tests.rs");

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_on_the_resize_frame() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 900.0));
        h.set("__page", json!("object"));
        let initial_width = dialog_rect(&h).width();
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        // Check the resize frame before an extra pass can correct its layout.
        h.fixture.ctx().options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN);
        for width in [1920.0, 1440.0] {
            h.fixture.room(egui::vec2(width, 900.0)).frame(Vec::new());
            let dialog = dialog_rect(&h);
            assert!(dialog.width() <= line + 0.5, "at {width} points the dialog {dialog:?} exceeds the {line}-point line");
            assert!(dialog.width() + 0.5 >= initial_width, "at {width} points the dialog {dialog:?} is squeezed from {initial_width}");
            assert_footer_inside(&h, dialog, effect, "object");
        }
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_line_width_before_canvas_layout() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = localized_drawing();
        {
            let mut app = h.app();
            app.adopt_context(h.fixture.ctx());
            assert!(app.canvas_view().is_none(), "the canvas has not laid out");
            app.run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        }
        h.settle();
        h.set("__page", json!("object"));
        let dialog = dialog_rect(&h);
        let line = Env::of_root(h.fixture.ctx()).tokens.size.dialog.wrap;
        assert!(dialog.width() <= line + 0.5, "the dialog {dialog:?} exceeds the {line}-point line");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_width_cap_in_a_narrow_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(500.0, 900.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.width() <= window.width() * 0.8 + 0.5, "the dialog {dialog:?} exceeds its width cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }

    #[test]
    fn floating_3d_dialog_keeps_its_height_cap_in_a_short_window() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut h = open_localized_dialog(effect, egui::vec2(1440.0, 600.0));
        h.set("__page", json!("object"));
        let window = h.fixture.ctx().content_rect();
        let dialog = dialog_rect(&h);
        assert!(dialog.height() <= window.height() * 0.9 + 0.5, "the dialog {dialog:?} exceeds its height cap in {window:?}");
        assert_footer_inside(&h, dialog, effect, "object");
        crate::i18n::set_current(crate::i18n::Lang::EN);
    }
}

pub(crate) mod tests_support;

mod unchanged_tests {
    use super::tests_support::ThreeD;
    use super::*;
    use serde_json::json;

    include!("../../../ui-egui/src/tests/support/dialogs/three_d/unchanged_tests.rs");

    #[test]
    fn unchanged_three_d_dialog_approval_keeps_the_exact_document_and_history() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                let mut h = existing_effect(effect);
                let (document, undo, revision) = {
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    (st.doc.clone(), st.history.undo.len(), st.revision)
                };
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                h.ok();
                let app = h.app();
                let st = app.session.active().unwrap();
                assert_eq!(st.history.undo.len(), undo, "unchanged approval adds no Undo (effect={effect}, preview={preview})");
                assert_eq!(st.doc, document, "unchanged approval preserves the exact stored effect");
                assert_eq!(st.revision, revision, "unchanged preview and approval do not change the revision");
            }
        }
    }

    #[test]
    fn unchanged_three_d_dialog_preview_cancel_and_ok_record_no_action_steps() {
        let effect = vectorcraft_effects::CLASSIC_EXTRUDE;
        for preview in [false, true] {
            for accept in [false, true] {
                let mut h = existing_effect(effect);
                let start = h.app().session.journal.len();
                h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                h.settle();
                h.set("preview", json!(preview));
                if accept {
                    h.ok();
                } else {
                    h.cancel();
                }
                assert!(
                    h.app().session.journal_for_action(start).is_empty(),
                    "unchanged dialog adds no recorded step (preview={preview}, accept={accept})"
                );
            }
        }
    }

    #[test]
    fn three_d_dialog_changed_options_commit_once_or_cancel() {
        for effect in [vectorcraft_effects::EXTRUDE, vectorcraft_effects::CLASSIC_EXTRUDE] {
            for preview in [false, true] {
                for accept in [false, true] {
                    let mut h = existing_effect(effect);
                    let (document, undo, start) = {
                        let app = h.app();
                        let st = app.session.active().unwrap();
                        (st.doc.clone(), st.history.undo.len(), app.session.journal.len())
                    };
                    h.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
                    h.settle();
                    h.set("preview", json!(preview));
                    h.set("rotationX", json!(25.0));
                    if accept {
                        h.ok();
                        {
                            let app = h.app();
                            let st = app.session.active().unwrap();
                            assert_eq!(st.history.undo.len(), undo + 1, "a changed approval saves once");
                            assert_ne!(st.doc, document);
                            assert_eq!(app.session.journal_for_action(start).len(), 1, "only the committed change records an action step");
                        }
                        h.app().run("edit.undo", json!({})).unwrap();
                    } else {
                        h.cancel();
                        assert!(h.app().session.journal_for_action(start).is_empty(), "cancel records no action step");
                    }
                    let app = h.app();
                    let st = app.session.active().unwrap();
                    assert_eq!(st.doc, document, "Cancel and Undo restore the exact effect");
                    assert_eq!(st.history.undo.len(), undo);
                }
            }
        }
    }
}

mod several_objects_tests {
    use serde_json::{Value, json};
    use vectorcraft_doc::{Document, NodeId};
    use vectorcraft_effects::{CLASSIC_EXTRUDE, CLASSIC_REVOLVE, EXTRUDE, REVOLVE};

    use super::tests_support::ThreeD;
    use super::*;

    const ROTATIONS: [&str; 3] = ["rotationX", "rotationY", "rotationZ"];

    /// The effects that open this dialog: the modern and the classic ones.
    fn effects() -> Vec<&'static str> {
        vectorcraft_effects::effect_catalog().into_iter().map(|info| info.id).filter(|id| vectorcraft_effects::is_three_d(id)).collect()
    }

    /// An open dialog that edits the effect of two objects.
    struct Edit {
        h: ThreeD,
        nodes: [u64; 2],
        /// The document and its undo steps before the dialog opened: its preview is on from the start.
        document: Document,
        steps: usize,
        item: Option<usize>,
    }

    impl Edit {
        /// The stored settings of each object's 3D effect, now and before the dialog opened.
        fn stored(&self) -> [Value; 2] {
            self.nodes.map(|node| stored(&document(&self.h), node, self.item))
        }

        fn before(&self) -> [Value; 2] {
            self.nodes.map(|node| stored(&self.document, node, self.item))
        }

        fn assert_untouched(&self, case: &str) {
            assert!(self.h.app().three_d_dialog().is_none(), "{case}: the dialog closes");
            assert_eq!(self.stored(), self.before(), "{case}");
            assert!(document(&self.h) == self.document, "{case}: the document changed");
            assert_eq!(undo_steps(&self.h), self.steps, "{case}");
        }
    }

    /// Two selected rectangles with `effect` at their own settings, in the object's effects or in those of its row
    /// `item`, and the dialog of the applied effect, opened by the question's Edit. It shows the settings of the first.
    fn editing(effect: &str, item: Value, settings: [Value; 2]) -> Edit {
        editing_first(effect, item, settings, 2)
    }

    /// [`editing`] with only the first `selected` of the two rectangles selected.
    fn editing_first(effect: &str, item: Value, settings: [Value; 2], selected: usize) -> Edit {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let rectangle = |app: &mut VectorcraftApp, x: i32| {
            let made = app.run("shape.rectangle", json!({"x": x, "y": 50, "width": 100, "height": 100})).unwrap();
            made["id"].as_u64().unwrap()
        };
        // Both are drawn first: new art takes the effects of the art drawn before it.
        let nodes = [rectangle(&mut app, 20), rectangle(&mut app, 160)];
        for name in ["Mark", "#ABCDEF", "#abcdef"] {
            let mark = rectangle(&mut app, 20);
            app.run("symbol.new", json!({"ids": [mark], "name": name})).unwrap();
        }
        for (node, own) in nodes.iter().zip(&settings) {
            app.run("effect.apply", json!({"ids": [node], "effect": effect, "item": item})).unwrap();
            // As an older file or a script stores them: only the settings given, in the form given.
            let document = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            let item = item.as_u64().map(|item| item as usize);
            document.node_mut(NodeId(*node)).unwrap().appearance.effects_mut(item).unwrap()[0].params = own.clone();
        }
        app.run("select.set", json!({"ids": nodes[..selected]})).unwrap();
        let mut h = ThreeD::new(app);
        h.settle();
        let (document, steps) = (document(&h), undo_steps(&h));
        h.app().run("effect.dialog", json!({"effect": effect, "item": item})).unwrap();
        h.settle();
        h.press("Edit");
        h.settle();
        assert!(h.app().three_d_dialog().is_some(), "{effect}: Edit opens the dialog");
        Edit { h, nodes, document, steps, item: item.as_u64().map(|item| item as usize) }
    }

    /// The stored settings of `node`'s 3D effect, in the object's effects or in those of its row `item`.
    fn stored(document: &Document, node: u64, item: Option<usize>) -> Value {
        document.node(NodeId(node)).unwrap().appearance.effects_at(item).unwrap()[0].params.clone()
    }

    fn document(h: &ThreeD) -> Document {
        Document::clone(&h.app().session.doc().unwrap().doc)
    }

    fn undo_steps(h: &ThreeD) -> usize {
        h.app().session.doc().unwrap().history.undo.len()
    }

    /// `settings` with `changes` over them.
    fn with(mut settings: Value, changes: Value) -> Value {
        settings.as_object_mut().unwrap().extend(changes.as_object().unwrap().clone());
        settings
    }

    /// The settings `keys` of `settings`, whole numbers alike whichever way they are stored.
    fn picked(settings: &Value, keys: &[&str]) -> Vec<Value> {
        keys.iter().map(|key| settings[*key].as_f64().map_or_else(|| settings[*key].clone(), |number| json!(number))).collect()
    }

    /// Opening the dialog, looking at each of its pages and pressing OK leaves every object with its own settings,
    /// also those that a file leaves out, stores as text or has with more decimals than the fields show.
    #[test]
    fn ok_without_a_change_keeps_the_settings_of_each_object() {
        for effect in effects() {
            // Preview off goes through the same request: two effects are enough for it.
            let previews: &[bool] = if [EXTRUDE, CLASSIC_EXTRUDE].contains(&effect) { &[true, false] } else { &[true] };
            for &preview in previews {
                let own = json!({"rotationX": 12.345678, "perspectiveAngle": "20", "lightHeight": 41.23456, "ambient": 33.3333});
                let mut edit = editing(effect, Value::Null, [own, json!({"rotationX": 33, "ambient": 60})]);
                edit.h.set("preview", json!(preview));
                for page in ["rotation", "lighting"] {
                    edit.h.set("__page", json!(page));
                }
                edit.h.ok();
                edit.assert_untouched(&format!("{effect}, preview {preview}"));
            }
        }
    }

    /// One changed setting reaches both objects, in the preview as after OK, and every other setting stays. Cancel,
    /// and setting it back before OK, leave the document as it was.
    #[test]
    fn one_changed_setting_reaches_every_object_and_the_others_stay() {
        for effect in effects() {
            // The effects share how the dialog ends: two of them are enough for the ends that keep the document.
            let ends: &[&str] = if [EXTRUDE, CLASSIC_EXTRUDE].contains(&effect) { &["OK", "Cancel", "back"] } else { &["OK"] };
            for &end in ends {
                let own = [json!({"rotationX": 12, "rotationY": 5, "ambient": 20}), json!({"rotationX": 33, "rotationY": 40.5, "ambient": 60})];
                let mut edit = editing(effect, Value::Null, own);
                let changed = edit.before().map(|own| with(own, json!({"rotationX": 25})));
                edit.h.set("rotationX", json!(25.0));
                assert_eq!(edit.stored(), changed, "{effect}: the preview");
                match end {
                    "OK" => {
                        edit.h.ok();
                        assert_eq!(edit.stored(), changed, "{effect}: after OK");
                        assert_eq!(undo_steps(&edit.h), edit.steps + 1, "{effect}");
                        continue;
                    }
                    "Cancel" => edit.h.cancel(),
                    _ => {
                        edit.h.set("rotationX", json!(12.0));
                        edit.h.ok();
                    }
                }
                edit.assert_untouched(&format!("{effect}, {end}"));
            }
        }
    }

    /// An edit of a fill's effect over the control port changes that fill's effect in each object.
    #[test]
    fn an_edit_of_a_fills_effect_keeps_the_settings_of_each_object() {
        for effect in [EXTRUDE, CLASSIC_EXTRUDE] {
            let mut edit = editing(effect, json!(0), [json!({"depth": 20}), json!({"depth": 80})]);
            let changed = edit.before().map(|own| with(own, json!({"rotationX": 25})));
            for (method, params) in [("ui.dialog.set", json!({"field": "rotationX", "value": 25})), ("ui.dialog.confirm", json!({}))] {
                let reply = crate::testing::control_reply(&mut edit.h.app(), method, params);
                assert!(reply.get("error").is_none_or(Value::is_null), "{effect}, {method}: {reply}");
                edit.h.settle();
            }
            assert!(edit.h.app().three_d_dialog().is_none(), "{effect}: the dialog closes");
            assert_eq!(edit.stored(), changed, "{effect}");
        }
    }

    /// Settings that mean something only together go together: a custom bevel with its name and points, a custom shading
    /// color with the choice of it, and maps with what their surface numbers count.
    #[test]
    fn settings_that_belong_together_reach_every_object_together() {
        let bevel = |name: &str, x: f64| json!({"bevel": "custom", "bevelName": name, "bevelProfile": [[0.0, 0.0], [x, 0.5], [1.0, 1.0]]});
        let map = |x: i32| json!([{"surface": 1, "symbol": "Mark", "x": x}]);
        let shading = |color: &str| json!({"shadingColor": "custom", "shadingCustom": color});
        let cases = [
            (EXTRUDE, bevel("Notch", 0.25), json!({"bevel": "none"}), bevel("Notch", 0.75), &["bevelProfile"][..]),
            (CLASSIC_EXTRUDE, bevel("Notch", 0.25), json!({"bevel": "classic"}), bevel("Groove", 0.25), &["bevelName"][..]),
            (CLASSIC_EXTRUDE, shading("#ff0000"), json!({}), shading("#00ff00"), &["shadingCustom"][..]),
            (CLASSIC_EXTRUDE, json!({"shadingCustom": "#ff0000"}), json!({"shadingCustom": "#0000ff"}), shading("#ff0000"), &["shadingColor"][..]),
            (
                CLASSIC_REVOLVE,
                json!({"mapArt": map(0), "mapRuns": true}),
                json!({"mapArt": map(5), "mapRuns": false}),
                json!({"mapArt": map(9), "mapRuns": true}),
                &["mapArt"][..],
            ),
        ];
        for (effect, first, second, after, edited) in cases {
            let mut edit = editing(effect, Value::Null, [with(first, json!({"rotationX": 12})), with(second, json!({"rotationX": 33}))]);
            let turned = edit.before().map(|own| own["rotationX"].clone());
            with_fields(&mut edit.h.app(), |dialog| {
                for key in edited {
                    let value = match &after[*key] {
                        Value::String(text) => text.clone().into(),
                        other => craft::ui::patterns::form_dialogs::FieldValue::Json(other.clone()),
                    };
                    dialog.set_field(*key, value);
                }
            });
            edit.h.settle();
            edit.h.ok();
            let keys: Vec<&str> = after.as_object().unwrap().keys().map(String::as_str).collect();
            for now in edit.stored() {
                assert_eq!(picked(&now, &keys), picked(&after, &keys), "{effect}: {edited:?}");
            }
            assert_eq!(edit.stored().map(|now| now["rotationX"].clone()), turned, "{effect}: {edited:?}");
        }
    }

    /// Light lists are one setting: an edited light gives both objects the list, and one put back gives neither.
    #[test]
    fn a_light_that_is_put_back_leaves_each_object_its_lights() {
        let lights = |color: &str| {
            let light = |rotation: i32| json!({"color": color, "intensity": 80, "rotation": rotation, "height": 30, "softness": 0, "behind": false});
            json!({"lights": [light(20), light(70)]})
        };
        for put_back in [false, true] {
            let mut edit = editing(EXTRUDE, Value::Null, [lights("#ff0000"), lights("#00ff00")]);
            edit.h.set("__page", json!("lighting"));
            edit.h.set("lightIntensity", json!(50.0));
            if put_back {
                edit.h.set("lightIntensity", json!(80.0));
            }
            edit.h.ok();
            if put_back {
                edit.assert_untouched("the light put back");
                continue;
            }
            let [first, second] = edit.stored();
            assert_eq!(first["lights"], second["lights"]);
            assert_ne!(first["lights"], edit.before()[0]["lights"]);
        }
    }

    /// A preset and a reset give every object each setting they set, also those that the first object has
    /// already, and leave the rest.
    #[test]
    fn presets_and_resets_give_every_object_what_they_set() {
        let own = [
            json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "depth": 20, "bevelRepeat": 2}),
            json!({"rotationX": 33, "rotationY": 12, "rotationZ": 7, "depth": 80, "bevel": "rounded", "bevelWidth": 9,
                "lightHeight": 50, "lightRotation": 10, "ambient": 60}),
        ];
        let defaults = vectorcraft_effects::default_params(EXTRUDE).unwrap();
        let bevels: Vec<&str> = defaults.as_object().unwrap().keys().map(String::as_str).filter(|key| key.starts_with("bevel")).collect();
        let lights = ["lightIntensity", "lightRotation", "lightHeight", "lightSoftness", "lightBehind", "lightColor", "ambient"];
        let preset = vectorcraft_effects::lighting_preset_params("right").unwrap();
        let all: Vec<&str> = ROTATIONS.into_iter().chain(bevels.iter().copied()).chain(lights).chain(["depth"]).collect();
        /// The page, what is done on it, the settings it gives with their values, and some that stay.
        type Case<'a> = (&'a str, fn(&mut ThreeD), Value, Vec<&'a str>, Vec<&'a str>);
        let cases: [Case; 4] = [
            (
                "rotation",
                |h| h.choose("Presets", "Front", "Top"),
                json!({"rotationX": -90, "rotationY": 0, "rotationZ": 0}),
                ROTATIONS.to_vec(),
                vec!["depth", "bevelWidth", "ambient"],
            ),
            ("lighting", |h| h.choose("Presets", "Standard", "Right"), preset, lights.to_vec(), vec!["depth", "rotationX", "bevelWidth"]),
            ("object", |h| h.press("Reset"), defaults.clone(), bevels, vec!["depth", "rotationX", "ambient"]),
            ("rotation", |h| h.press("Reset all"), defaults.clone(), all, vec![]),
        ];
        for (page, act, after, given, kept) in cases {
            let mut edit = editing(EXTRUDE, Value::Null, own.clone());
            edit.h.set("__page", json!(page));
            act(&mut edit.h);
            edit.h.settle();
            edit.h.ok();
            for (now, before) in edit.stored().into_iter().zip(edit.before()) {
                let drawn = vectorcraft_effects::merged_params(EXTRUDE, &now);
                assert_eq!(picked(&drawn, &given), picked(&after, &given), "{page}");
                assert_eq!(picked(&now, &kept), picked(&before, &kept), "{page}");
            }
        }
    }

    /// Sets `fields` one after the other, each as the rows write it.
    fn write(h: &mut ThreeD, fields: &[(&str, Value)]) {
        for (key, value) in fields {
            with_fields(&mut h.app(), |dialog| match value {
                Value::String(text) => dialog.set_field(*key, text.clone().into()),
                Value::Bool(on) => dialog.set_field(*key, (*on).into()),
                other => dialog.set_field(*key, craft::ui::patterns::form_dialogs::FieldValue::Json(other.clone())),
            });
            h.settle();
        }
    }

    fn bevel(name: &str) -> Value {
        json!({"bevel": "custom", "bevelName": name, "bevelProfile": [[0.0, 0.0], [0.25, 0.5], [1.0, 1.0]]})
    }

    fn pick_bevel(h: &mut ThreeD, name: &str) {
        let bevel = bevel(name);
        write(h, &["bevel", "bevelName", "bevelProfile"].map(|key| (key, bevel[key].clone())));
    }

    /// What is set back before OK leaves every object as it was, in the preview and after OK, also where the dialog keeps
    /// the name and points of a bevel that was tried or writes a list with every value it stands for.
    #[test]
    fn what_is_set_back_before_ok_leaves_each_object_its_settings() {
        /// The case, the effect, the settings of the two objects and the page with what is done on it.
        type Case = (&'static str, &'static str, [Value; 2], &'static str, fn(&mut ThreeD));
        let sparse_art = || json!({"mapArt": [{"surface": 1, "symbol": "Mark"}]});
        let lights = || json!({"lights": [{"intensity": 30, "rotation": 15}, {"intensity": 60}]});
        let red = || json!({"shadingColor": "custom", "shadingCustom": "#ff0000"});
        let custom = |h: &mut ThreeD| {
            pick_bevel(h, "Groove");
            h.set("bevel", json!("none"));
        };
        let cases: [Case; _] = [
            ("a custom bevel", EXTRUDE, [json!({}), bevel("Notch")], "object", custom),
            ("a custom bevel", CLASSIC_EXTRUDE, [json!({}), bevel("Notch")], "object", custom),
            ("the case of a color", CLASSIC_EXTRUDE, [json!({"shadingColor": "custom", "shadingCustom": "#FF00AA"}), red()], "lighting", |h| {
                write(h, &[("shadingCustom", json!("#00ff00")), ("shadingCustom", json!("#ff00aa"))]);
            }),
            ("a light with one setting", EXTRUDE, [json!({"lights": [{"intensity": 80}]}), lights()], "lighting", |h| {
                h.set("lightIntensity", json!(50.0));
                h.set("lightIntensity", json!(80.0));
            }),
            ("a light with one setting", CLASSIC_EXTRUDE, [json!({"lights": [{"intensity": 80}, {}]}), lights()], "lighting", |h| {
                h.set("lightIntensity", json!(50.0));
                h.set("lightIntensity", json!(80.0));
            }),
            ("a map put back", CLASSIC_EXTRUDE, [sparse_art(), json!({"mapArt": [{"surface": 2, "symbol": "Mark"}]})], "mapArt", |h| {
                h.choose("Symbol", "Mark", "None");
                h.choose("Symbol", "None", "Mark");
            }),
        ];
        let mut changed = vec![];
        for (name, effect, own, page, act) in cases {
            let mut edit = editing(effect, Value::Null, own);
            edit.h.set("__page", json!(page));
            act(&mut edit.h);
            edit.h.settle();
            let previewed = document(&edit.h) != edit.document;
            edit.h.ok();
            if previewed || document(&edit.h) != edit.document || undo_steps(&edit.h) != edit.steps {
                changed.push(format!("{effect}, {name}: preview {previewed}, {:?}", edit.stored()));
            }
        }
        assert!(changed.is_empty(), "{changed:#?}");
    }

    /// A light list that was changed reaches every object, whatever the single light under it holds, and one that was not
    /// changed reaches none.
    #[test]
    fn a_changed_light_list_is_sent_whatever_the_single_light_holds() {
        for selected in [1, 2] {
            for change_list in [false, true] {
                let own = [json!({"lights": [{"intensity": 80}], "lightIntensity": 80}), json!({"lights": [{"intensity": 60, "rotation": 15}]})];
                let mut edit = editing_first(EXTRUDE, Value::Null, own, selected);
                // From another page the single light is set, which a list hides.
                edit.h.set("__page", json!("object"));
                edit.h.set("lightIntensity", json!(30.0));
                edit.h.set("__page", json!("lighting"));
                if change_list {
                    edit.h.set("lightIntensity", json!(30.0));
                }
                edit.h.ok();
                for (now, before) in edit.stored().iter().zip(edit.before()).take(selected) {
                    assert_eq!(now["lightIntensity"].as_f64(), Some(30.0), "{selected} selected");
                    if change_list {
                        assert_eq!(now["lights"][0]["intensity"].as_f64(), Some(30.0), "{selected} selected: {now}");
                    } else {
                        assert_eq!(now["lights"], before["lights"], "{selected} selected");
                    }
                }
            }
        }
    }

    /// A light list the effect does not take is refused, also with Shading turned off again, and nothing else commits.
    #[test]
    fn a_light_list_the_effect_does_not_take_is_refused() {
        for (lights, preview) in [(json!([]), true), (json!([]), false), (json!([{"typo": 1}]), true), (json!([{"typo": 1}]), false)] {
            let mut edit = editing(EXTRUDE, Value::Null, [json!({"shade": false}), json!({"depth": 80})]);
            edit.h.set("preview", json!(preview));
            edit.h.set("__page", json!("lighting"));
            edit.h.set("shade", json!(true));
            edit.h.set("ambient", json!(70.0));
            edit.h.set("lights", lights.clone());
            edit.h.set("shade", json!(false));
            let reply = crate::testing::control_reply(&mut edit.h.app(), "ui.dialog.confirm", json!({}));
            edit.h.settle();
            assert!(edit.h.app().three_d_dialog().is_some(), "{lights}, preview {preview}: {reply}");
            edit.h.cancel();
            edit.assert_untouched("a refused light list");
        }
    }

    /// The lights and the custom shading color of the classic effects can be changed on a surface that is not lit, and
    /// the change reaches every object.
    #[test]
    fn a_light_changed_on_an_unlit_surface_reaches_every_object() {
        for effect in [CLASSIC_EXTRUDE, CLASSIC_REVOLVE, vectorcraft_effects::CLASSIC_ROTATE] {
            let own = || [json!({"surface": "none", "shadingColor": "custom"}), json!({"surface": "diffuse", "ambient": 10})];
            let mut edit = editing(effect, Value::Null, own());
            edit.h.set("__page", json!("lighting"));
            edit.h.set("lightIntensity", json!(40.0));
            write(&mut edit.h, &[("shadingCustom", json!("#00ff00"))]);
            edit.h.ok();
            for (now, before) in edit.stored().iter().zip(edit.before()) {
                assert_eq!(now["lightIntensity"].as_f64(), Some(40.0), "{effect}: {now}");
                assert_eq!(picked(now, &["shadingColor", "shadingCustom"]), [json!("custom"), json!("#00ff00")], "{effect}");
                assert_eq!(picked(now, &["surface", "ambient"]), picked(&before, &["surface", "ambient"]), "{effect}");
            }
            let mut edit = editing(effect, Value::Null, own());
            edit.h.set("__page", json!("lighting"));
            edit.h.press("Add Light");
            edit.h.settle();
            edit.h.ok();
            assert_eq!(edit.stored().map(|now| now["lights"].as_array().map(Vec::len)), [Some(2); 2], "{effect}");
        }
    }

    /// Names that read like colors are names: another letter case is another symbol or bevel.
    #[test]
    fn a_name_that_reads_like_a_color_is_compared_as_a_name() {
        let named = |name: &str| json!([{"surface": 1, "symbol": name}]);
        let other = [
            (CLASSIC_EXTRUDE, json!({"mapArt": named("#ABCDEF")}), "mapArt", named("#abcdef")),
            (EXTRUDE, bevel("#ABCDEF"), "bevelName", json!("#abcdef")),
        ];
        for (effect, first, key, changed) in other {
            let mut edit = editing(effect, Value::Null, [first, json!({})]);
            write(&mut edit.h, &[(key, changed.clone())]);
            edit.h.ok();
            assert_eq!(edit.stored().map(|now| now[key].clone()), [changed.clone(), changed], "{effect}");
        }
    }

    /// What a preset set is sent also when Shading is turned off after it.
    #[test]
    fn a_lighting_preset_reaches_every_object_with_shading_turned_off_after_it() {
        let mut edit = editing(EXTRUDE, Value::Null, [json!({}), json!({"lightRotation": 10, "ambient": 60})]);
        edit.h.set("__page", json!("lighting"));
        edit.h.choose("Presets", "Standard", "Right");
        edit.h.set("shade", json!(false));
        edit.h.ok();
        let preset = vectorcraft_effects::lighting_preset_params("right").unwrap();
        let keys = ["lightRotation", "lightHeight", "ambient"];
        for now in edit.stored() {
            assert_eq!(now["shade"], json!(false));
            assert_eq!(picked(&now, &keys), picked(&preset, &keys));
        }
    }

    /// A setting that is changed while the choice it belongs to is on, and that choice then put back off, is a change like
    /// the others: every object gets it, and keeps its own choice.
    #[test]
    fn a_setting_changed_under_a_choice_that_is_put_back_reaches_every_object() {
        let unlit = json!({"surface": "none"});
        let cases = [
            (EXTRUDE, json!({}), json!({"shadow": true, "shadowDistance": 20}), ("shadow", json!(true), json!(false)), "shadowDistance"),
            (EXTRUDE, json!({"shade": false}), json!({"lightHeight": 50}), ("shade", json!(true), json!(false)), "lightHeight"),
            (
                CLASSIC_REVOLVE,
                json!({"surface": "diffuse"}),
                json!({"highlightSize": 40}),
                ("surface", json!("plastic"), json!("diffuse")),
                "highlightSize",
            ),
            (CLASSIC_EXTRUDE, unlit, json!({"ambient": 10}), ("surface", json!("diffuse"), json!("none")), "ambient"),
        ];
        for (effect, first, second, (choice, on, off), key) in cases {
            let mut edit = editing(effect, Value::Null, [first, second]);
            edit.h.set("__page", json!("lighting"));
            edit.h.set(choice, on);
            edit.h.set(key, json!(70.0));
            edit.h.set(choice, off);
            for shown in ["the preview", "after OK"] {
                for (now, before) in edit.stored().iter().zip(edit.before()) {
                    assert_eq!((now[key].as_f64(), &now[choice]), (Some(70.0), &before[choice]), "{effect}, {key}: {shown}");
                }
                if shown == "the preview" {
                    edit.h.ok();
                }
            }
        }
    }

    /// The name or the points of a custom bevel that a script sets without one reach every object.
    #[test]
    fn a_bevel_name_or_points_set_by_a_script_reach_every_object() {
        let points = json!([[0.0, 0.0], [0.75, 0.5], [1.0, 1.0]]);
        for (effect, key, value) in [(EXTRUDE, "bevelName", json!("Groove")), (CLASSIC_EXTRUDE, "bevelProfile", points)] {
            let mut edit = editing(effect, Value::Null, [json!({}), bevel("Notch")]);
            let changed = edit.before().map(|own| with(own, json!({key: value})));
            edit.h.set("__page", json!("object"));
            edit.h.set(key, value);
            edit.h.ok();
            assert_eq!(edit.stored(), changed, "{effect}, {key}");
        }
    }

    /// While the first object has no map, what its maps would be placed on and a map that is added and cleared leave the
    /// maps of the others.
    #[test]
    fn the_maps_of_the_others_stay_while_the_first_object_has_none() {
        let acts: [fn(&mut ThreeD); 3] = [
            |h| h.set("mapRuns", json!(true)),
            |h| {
                h.choose("Symbol", "None", "Mark");
                h.press("Clear");
            },
            |h| {
                h.choose("Symbol", "None", "Mark");
                h.press("Clear All");
            },
        ];
        for act in acts {
            let art = json!({"mapArt": [{"surface": 1, "symbol": "Mark", "x": 7}]});
            let mut edit = editing(CLASSIC_REVOLVE, Value::Null, [json!({}), art.clone()]);
            edit.h.set("__page", json!("mapArt"));
            act(&mut edit.h);
            edit.h.settle();
            assert_eq!(edit.stored()[1], with(art.clone(), json!({"mapRuns": true})), "the preview");
            edit.h.ok();
            assert_eq!(edit.stored()[1], with(art, json!({"mapRuns": true})), "after OK");
        }
    }

    /// Reset after a bevel that was only tried gives every object the bevel settings it stands for, and not the name and
    /// points of the tried one.
    #[test]
    fn a_reset_after_a_tried_bevel_leaves_the_name_and_points_of_each_bevel() {
        let mut edit = editing(EXTRUDE, Value::Null, [json!({}), bevel("Notch")]);
        edit.h.set("__page", json!("object"));
        pick_bevel(&mut edit.h, "Groove");
        edit.h.press("Reset");
        edit.h.settle();
        edit.h.ok();
        let [first, second] = edit.stored();
        assert!(first.get("bevelName").is_none(), "{first}");
        let own = with(bevel("Notch"), json!({"bevel": "none"}));
        let keys = ["bevel", "bevelName", "bevelProfile"];
        assert_eq!(picked(&second, &keys), picked(&own, &keys));
    }

    /// Clearing the map that the dialog opened with clears the maps of every object.
    #[test]
    fn a_cleared_map_is_cleared_in_every_object() {
        for clear in ["Clear", "Clear All"] {
            let art = |x: i32, runs: bool| json!({"rotationX": x, "mapArt": [{"surface": 1, "symbol": "Mark", "x": x}], "mapRuns": runs});
            let mut edit = editing(CLASSIC_REVOLVE, Value::Null, [art(12, false), art(33, true)]);
            edit.h.set("__page", json!("mapArt"));
            edit.h.press(clear);
            edit.h.settle();
            edit.h.ok();
            assert_eq!(edit.stored().map(|now| now["mapArt"].clone()), [json!([]), json!([])], "{clear}");
            assert_eq!(edit.stored().map(|now| now["rotationX"].clone()), [json!(12), json!(33)], "{clear}");
        }
    }

    /// Several presets in one dialog and a later change by hand: every object gets what the dialog shows at the end of
    /// the settings that the presets set, also where that is the value the dialog opened with.
    #[test]
    fn a_change_after_several_presets_reaches_every_object() {
        let own = [json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0, "depth": 20}), json!({"rotationX": 33, "rotationY": 12, "depth": 80})];
        let mut edit = editing(EXTRUDE, Value::Null, own);
        edit.h.set("__page", json!("rotation"));
        edit.h.choose("Presets", "Front", "Top");
        edit.h.choose("Presets", "Top", "Left");
        edit.h.set("__page", json!("lighting"));
        edit.h.choose("Presets", "Standard", "Right");
        edit.h.set("__page", json!("rotation"));
        for key in ROTATIONS {
            edit.h.set(key, json!(0.0));
        }
        edit.h.ok();
        let light = vectorcraft_effects::lighting_preset_params("right").unwrap();
        for (now, before) in edit.stored().into_iter().zip(edit.before()) {
            assert_eq!(picked(&now, &ROTATIONS), [json!(0.0), json!(0.0), json!(0.0)]);
            assert_eq!(picked(&now, &["lightRotation", "lightHeight"]), picked(&light, &["lightRotation", "lightHeight"]));
            assert_eq!(now["depth"], before["depth"]);
        }
    }

    /// What a preset set is forgotten with the dialog: Cancel brings the drawing back, and a dialog opened after Cancel or
    /// OK gives the other object no rotation.
    #[test]
    fn a_reopened_dialog_forgets_the_presets_of_the_last_one() {
        for cancel in [true, false] {
            let own = [json!({"rotationX": 0, "rotationY": 0, "rotationZ": 0}), json!({"rotationX": 33, "rotationY": 12, "rotationZ": 7})];
            let mut edit = editing(EXTRUDE, Value::Null, own);
            edit.h.set("__page", json!("rotation"));
            edit.h.choose("Presets", "Front", "Top");
            if cancel {
                edit.h.cancel();
                assert!(document(&edit.h) == edit.document, "Cancel restores the drawing");
                assert_eq!(undo_steps(&edit.h), edit.steps);
            } else {
                edit.h.ok();
                // The preset gave both the same rotation: the second gets its own again.
                let own = edit.before()[1].clone();
                let mut app = edit.h.app();
                let document = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
                document.node_mut(NodeId(edit.nodes[1])).unwrap().appearance.effects_mut(None).unwrap()[0].params = own;
            }
            (edit.document, edit.steps) = (document(&edit.h), undo_steps(&edit.h));
            let rotations = edit.before().map(|own| picked(&own, &ROTATIONS));
            assert_ne!(rotations[0], rotations[1]);
            edit.h.app().run("effect.dialog", json!({"effect": EXTRUDE, "item": null})).unwrap();
            edit.h.settle();
            edit.h.press("Edit");
            edit.h.settle();
            edit.h.set("depth", json!(70.0));
            assert_eq!(edit.stored().map(|now| picked(&now, &ROTATIONS)), rotations, "the preview");
            edit.h.ok();
            assert_eq!(edit.stored().map(|now| picked(&now, &ROTATIONS)), rotations, "after OK");
        }
    }

    /// A new effect takes every setting the dialog shows, and Last Effect repeats them all.
    #[test]
    fn a_new_effect_gets_every_setting_and_last_effect_repeats_them() {
        let Edit { mut h, nodes, .. } = editing(REVOLVE, Value::Null, [json!({"offset": 5}), json!({"offset": 9})]);
        h.cancel();
        for node in nodes {
            h.app().run("effect.remove", json!({"ids": [node], "index": 0, "item": null})).unwrap();
        }
        h.app().run("effect.dialog", json!({"effect": REVOLVE, "item": null})).unwrap();
        h.settle();
        h.set("rotationX", json!(25.0));
        h.ok();
        let last = h.app().last_effect.clone().unwrap();
        assert_eq!(last.0, REVOLVE);
        let defaults = vectorcraft_effects::default_params(REVOLVE).unwrap();
        let fresh = nodes[0];
        h.app().run("effect.remove", json!({"ids": [fresh], "index": 0, "item": null})).unwrap();
        h.app().run("select.set", json!({"ids": [fresh]})).unwrap();
        assert!(document(&h).node(NodeId(fresh)).unwrap().appearance.effects.is_empty());
        h.app().run("effect.applyLast", json!({})).unwrap();
        for (key, default) in defaults.as_object().unwrap().iter().filter(|(_, default)| !default.is_null()) {
            let expected = if key == "rotationX" { json!(25) } else { default.clone() };
            for params in [&last.1, &stored(&document(&h), nodes[0], None), &stored(&document(&h), nodes[1], None)] {
                assert_eq!(picked(params, &[key]), picked(&json!({key: expected}), &[key]), "{key}");
            }
        }
    }
}
