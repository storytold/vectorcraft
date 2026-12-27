//! The 3D and Materials panel drawn headless: its Window menu entry, the object types applying or
//! changing a 3D effect, the dialogs' controls for the applied effect, and one undo step for a
//! drag or a typed value.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::testing::Fixture;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::{set_type, show};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/panels/three_d/tests.rs");

/// The ids of the effects of objects `ids`, in order.
fn effect_ids(app: &VectorcraftApp, ids: &[u64]) -> Vec<Vec<String>> {
    let st = app.session.active().unwrap();
    ids.iter().map(|id| st.doc.node(vectorcraft_doc::NodeId(*id)).unwrap().appearance.effects.iter().map(|e| e.id.clone()).collect()).collect()
}

#[test]
fn an_object_type_reaches_every_selected_object_in_one_undo_step() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.inflate", "item": null})).unwrap();
    let c = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    // The first object already has the type; the second has another; the third has none.
    for order in [[a, b, c], [c, b, a]] {
        app.run("select.set", json!({"ids": order})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        let history = undo_len(&app);
        set_type(&mut app, "extrude").unwrap();
        assert_eq!(effect_ids(&app, &[a, b, c]), vec![vec!["threeD.extrude".to_string()]; 3], "{order:?}");
        assert_eq!(undo_len(&app), history + 1, "{order:?}");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.doc().unwrap().doc, before, "{order:?}");
    }
    // Every selected object already has the type: nothing is recorded.
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    let history = undo_len(&app);
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(undo_len(&app), history);
}

/// The strip shows the first selected object's type. While the types differ, a pick of that type, on the strip or in the
/// More tabs menu, applies it to every selected object as one undo step; once they agree, it records nothing.
#[test]
fn a_pick_of_the_type_shown_applies_it_to_a_mixed_selection() {
    use craft::ui::contract::Role;
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.revolve", "item": null})).unwrap();
    let c = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    let mixed = effect_ids(&app, &[a, b, c]);
    let all = |id: &str| vec![vec![id.to_string()]; 3];
    let history = undo_len(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    assert_eq!(effect_ids(&panel.app(), &[a, b, c]), mixed, "showing the panel applies nothing");
    assert_eq!(undo_len(&panel.app()), history);

    panel.click_role("Extrude", Role::TAB);
    assert_eq!(effect_ids(&panel.app(), &[a, b, c]), all("threeD.extrude"), "a click on the tab shown applies it");
    assert_eq!(undo_len(&panel.app()), history + 1);
    panel.click_role("Extrude", Role::TAB);
    assert_eq!(undo_len(&panel.app()), history + 1, "every object already has the type");

    panel.app().run("edit.undo", json!({})).unwrap();
    // Narrows the strip until it has a More tabs menu.
    panel.pick_hidden_tab("Inflate");
    assert_eq!(effect_ids(&panel.app(), &[a, b, c]), all("threeD.inflate"));
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [a, b, c]})).unwrap();
    panel.frame();
    assert_eq!(effect_ids(&panel.app(), &[a, b, c]), mixed);
    panel.click("More tabs");
    panel.frame();
    panel.click_menu_item("Extrude");
    assert_eq!(effect_ids(&panel.app(), &[a, b, c]), all("threeD.extrude"), "the menu's row of the tab shown applies it");
    assert_eq!(undo_len(&panel.app()), history + 1);
}

/// Revolve's view picker is reachable without the pointer, previews no merely highlighted entry, returns focus on
/// Escape, and commits a chosen view in one undo step.
#[test]
fn revolve_rotation_presets_select_by_keyboard_and_undo_as_one_step() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    set_type(&mut app, "revolve").unwrap();
    *app.three_d_page_mut() = "rotation".into();
    app.session.doc_mut().unwrap().mark_saved();
    let before = app.session.doc().unwrap().doc.clone();
    let history = undo_len(&app);
    let mut panel = Panel::new(app, show);
    assert!(panel.shows_role("Presets", Role::COMBO_BOX));
    assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Front"));
    panel.focus("Presets");
    assert!(panel.focused_role("Presets", Role::COMBO_BOX));
    panel.key(Key::Enter, Modifiers::NONE);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(panel.app().session.doc().unwrap().doc, before, "highlighting a view edits nothing");
    panel.key(Key::Escape, Modifiers::NONE);
    assert!(panel.focused_role("Presets", Role::COMBO_BOX), "Escape returns focus to the picker");
    assert_eq!(panel.app().session.doc().unwrap().doc, before);
    assert_eq!(undo_len(&panel.app()), history);

    panel.key(Key::Enter, Modifiers::NONE);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Back"));
    assert!(panel.focused_role("Presets", Role::COMBO_BOX));
    let changed = panel.app().session.doc().unwrap().doc.clone();
    assert_ne!(changed, before);
    assert_eq!(undo_len(&panel.app()), history + 1);
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.frame();
    assert_eq!(panel.app().session.doc().unwrap().doc, before);
    assert!(!panel.app().session.doc().unwrap().is_dirty());
    assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Front"));
    panel.app().run("edit.redo", json!({})).unwrap();
    panel.frame();
    assert_eq!(panel.app().session.doc().unwrap().doc, changed);
}

/// Different rotations have no shared preset. Choosing one unifies every object in one undo step.
#[test]
fn revolve_rotation_presets_show_custom_for_mixed_axes_and_apply_to_every_object() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    for mixed_axis in ["rotationX", "rotationY", "rotationZ"] {
        let mut app = app();
        let a = app.session.active().unwrap().selection.objects[0].0;
        set_type(&mut app, "revolve").unwrap();
        let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        let mut params = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        params[mixed_axis] = json!(90.0);
        app.run("effect.apply", json!({"effect": "threeD.revolve", "item": null, "params": params})).unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        *app.three_d_page_mut() = "rotation".into();
        app.session.doc_mut().unwrap().mark_saved();
        let before = app.session.doc().unwrap().doc.clone();
        let history = undo_len(&app);
        let mut panel = Panel::new(app, show);
        for ids in [[a, b], [b, a]] {
            panel.app().run("select.set", json!({"ids": ids})).unwrap();
            panel.frame();
            assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Custom"), "{mixed_axis}");
            assert_eq!(panel.app().session.doc().unwrap().doc, before, "reading a mixed preset edits nothing");
            assert_eq!(undo_len(&panel.app()), history);
        }

        panel.focus("Presets");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.key(Key::Home, Modifiers::NONE);
        assert_eq!(panel.app().session.doc().unwrap().doc, before, "highlighting Front edits nothing");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        {
            let app = panel.app();
            let doc = &app.session.doc().unwrap().doc;
            for id in [a, b] {
                let params = &doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params;
                let params = vectorcraft_effects::merged_params("threeD.revolve", params);
                for key in ["rotationX", "rotationY", "rotationZ"] {
                    assert_eq!(params[key].as_f64(), Some(0.0), "Front applies to {id}'s {key}");
                }
            }
        }
        assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Front"));
        assert!(panel.focused_role("Presets", Role::COMBO_BOX));
        let changed = panel.app().session.doc().unwrap().doc.clone();
        assert_eq!(undo_len(&panel.app()), history + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.doc().unwrap().doc, before);
        assert!(!panel.app().session.doc().unwrap().is_dirty());
        assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Custom"));
        panel.app().run("edit.redo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.doc().unwrap().doc, changed);
        assert_eq!(panel.value_role("Presets", Role::COMBO_BOX).as_deref(), Some("Front"));
    }
}

/// A checkbox setting the selected effects hold with different values shows a dash, leaves the
/// controls it guards available, and another change leaves it as each effect has it.
#[test]
fn a_mixed_checkbox_shows_a_dash_and_another_change_keeps_each_effects_value() {
    use crate::panels::tests_appearance::{click, frame_events, text_rect};
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"shade": false}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let texts = frame_events(&ctx, &mut app, vec![], show);
    click(&ctx, &mut app, text_rect(&texts, "Lighting").center(), show);
    let nodes = controls(&mut app, &ctx);
    assert_eq!(named(&nodes, "Shading").toggled(), Some(egui::accesskit::Toggled::Mixed), "a mixed Shading shows a dash");
    let behind = named(&nodes, "Light behind the object");
    assert!(!behind.is_disabled(), "a mixed Shading leaves the light settings available");
    assert!(!named(&nodes, "Add Light").is_disabled());
    let at = behind.bounds().map(|r| egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)).unwrap();
    let history = undo_len(&app);
    click(&ctx, &mut app, at, show);
    assert_eq!(undo_len(&app), history + 1);
    let params = |id: u64| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params.clone();
    let merged = |id: u64| vectorcraft_effects::merged_params("threeD.extrude", &params(id));
    assert_eq!((merged(a)["shade"].clone(), merged(b)["shade"].clone()), (json!(true), json!(false)));
    assert_eq!((merged(a)["lightBehind"].clone(), merged(b)["lightBehind"].clone()), (json!(true), json!(true)));
    // A single light whose settings differ: Add Light is off.
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"lightIntensity": 40.0}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    assert!(named(&controls(&mut app, &ctx), "Add Light").is_disabled());
}

/// The Bevel heading's Reset sets every bevel setting back to its default on each selected Extrude &
/// Bevel, as one undo step, and leaves Depth and the rotation as each effect has them. With every
/// bevel setting at its default it is off and records nothing.
#[test]
fn the_bevel_reset_restores_only_the_bevel_settings_of_each_selected_effect() {
    use crate::panels::tests_appearance::click;
    let mut app = app();
    let bevelled = json!({"bevel": "rounded", "bevelWidth": 9.0, "bevelHeight": 6.0, "bevelRepeat": 3, "bevelSpace": 20.0, "bevelInside": true, "bevelBothSides": true, "depth": 70.0, "rotationX": 15.0});
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": bevelled})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"bevel": "cove", "bevelWidth": 2.0, "depth": 30.0}}))
        .unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let nodes = controls(&mut app, &ctx);
    let reset = named(&nodes, "Reset");
    assert!(!reset.is_disabled(), "changed bevel settings turn Reset on");
    let at = reset.bounds().map(|r| egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)).unwrap();
    let history = undo_len(&app);
    click(&ctx, &mut app, at, show);
    assert_eq!(undo_len(&app), history + 1, "one undo step for both objects");
    let defaults = vectorcraft_effects::default_params("threeD.extrude").unwrap();
    let merged = |app: &VectorcraftApp, id: u64| {
        let params = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params.clone();
        vectorcraft_effects::merged_params("threeD.extrude", &params)
    };
    for id in [a, b] {
        for key in ["bevel", "bevelWidth", "bevelHeight", "bevelRepeat", "bevelSpace", "bevelInside", "bevelBothSides"] {
            // A whole number the panel wrote is a JSON integer: the same number as the default's.
            let (got, want) = (&merged(&app, id)[key], &defaults[key]);
            assert!(got == want || got.as_f64().is_some_and(|v| Some(v) == want.as_f64()), "{key} of {id}: {got} for {want}");
        }
    }
    assert_eq!((merged(&app, a)["depth"].as_f64(), merged(&app, b)["depth"].as_f64()), (Some(70.0), Some(30.0)));
    assert_eq!(merged(&app, a)["rotationX"], 15.0);
    let nodes = controls(&mut app, &ctx);
    assert!(named(&nodes, "Reset").is_disabled(), "every bevel setting at its default: Reset is off");
    let history = undo_len(&app);
    click(&ctx, &mut app, at, show);
    assert_eq!(undo_len(&app), history, "an unavailable Reset records nothing");
}

#[test]
fn delete_graphic_deletes_the_selected_graphic_in_one_undo_step() {
    let mut app = app();
    for name in ["Logo", "Badge"] {
        app.run("threeD.addGraphic", json!({"name": name})).unwrap();
    }
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    assert!(!panel.enabled("Delete Graphic"), "no graphic is selected");
    panel.click("Logo");
    let history = undo_len(&panel.app());
    panel.click("Delete Graphic");
    assert_eq!(symbols(&panel.app()), ["Logo", "Badge"], "it asks first");
    answer_yes(&mut panel);
    assert_eq!(symbols(&panel.app()), ["Badge"]);
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert!(!panel.enabled("Delete Graphic"), "the selected graphic is gone");
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(symbols(&panel.app()), ["Logo", "Badge"]);
    // Another document's graphic of the same name is not selected.
    panel.click("Badge");
    assert!(panel.enabled("Delete Graphic"));
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    panel.app().run("threeD.addGraphic", json!({"name": "Badge"})).unwrap();
    panel.frame();
    assert!(!panel.enabled("Delete Graphic"));
}

/// The Delete key in the thumbnails asks about the selected graphic, and art added later under its
/// name starts unselected.
#[test]
fn the_delete_key_deletes_the_selected_graphic() {
    let mut app = app();
    for name in ["Logo", "Badge"] {
        app.run("threeD.addGraphic", json!({"name": name})).unwrap();
    }
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    panel.click("Logo");
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    answer_yes(&mut panel);
    assert_eq!(symbols(&panel.app()), ["Badge"]);
    // Nothing is selected now, so the key asks about no other graphic.
    panel.key(egui::Key::Delete, egui::Modifiers::NONE);
    let host = panel.app().dialogs().expect("a window");
    assert!(host.with(|h| h.open_dialogs()).is_empty());
    panel.app().run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    panel.frame();
    assert!(!panel.enabled("Delete Graphic"));
}

/// Commands can delete the selected graphic and store other art under its name before the panel is
/// drawn again, as while it is closed. That art starts unselected.
#[test]
fn a_graphic_replaced_between_two_frames_starts_unselected() {
    let mut app = app();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    panel.click("Logo");
    assert!(panel.enabled("Delete Graphic"));
    // An edit that leaves the graphic alone keeps it selected.
    panel.app().run("threeD.addGraphic", json!({"name": "Badge"})).unwrap();
    panel.frame();
    assert!(panel.enabled("Delete Graphic"), "Logo is still selected");
    panel.app().run("symbol.delete", json!({"name": "Logo"})).unwrap();
    panel.app().run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Badge", "Logo"]);
    assert!(!panel.enabled("Delete Graphic"), "the new Logo is not the graphic that was selected");
    // Undo takes a graphic away as well.
    panel.click("Logo");
    assert!(panel.enabled("Delete Graphic"));
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.app().run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Badge", "Logo"]);
    assert!(!panel.enabled("Delete Graphic"), "the Logo added after Undo is not the graphic that was selected");
}

#[test]
fn switching_documents_dismisses_a_graphics_context_menu() {
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("threeD.addGraphic", json!({"name": "Logo"})).unwrap();
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    panel.secondary_click("Logo");
    assert!(panel.shows_role("Delete Graphic", Role::MENU_ITEM));
    panel.app().run("window.previousDocument", json!({})).unwrap();
    panel.frame();
    panel.frame();
    assert_eq!(symbols(&panel.app()), ["Logo"]);
    assert!(!panel.shows_role("Delete Graphic", Role::MENU_ITEM), "the menu was opened on another document's graphic");
}

#[test]
fn three_d_graphics_accepts_artwork_only_from_its_document() {
    use crate::panel_drag::PanelDrag;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::{ListDrag, ShowCollection as _};
    use craft::ui::list::{List, ListRow};
    use craft::ui::runtime::drag;

    fn with_artwork(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        let st = app.session.active().unwrap();
        let payload = PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
        ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
            let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
            List::<usize>::new("Artwork")
                .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
                .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
        });
        show(app, ui);
    }

    let mut app = app();
    let source = app.session.active().unwrap().uid;
    let first = app.session.active().unwrap().selection.objects[0];
    let add_existing = |app: &mut VectorcraftApp| app.run("threeD.addGraphic", json!({"name": "Existing Graphic"})).unwrap();
    add_existing(&mut app);
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let second = app.run("shape.rectangle", json!({"x": 30, "y": 30, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    add_existing(&mut app);
    assert_eq!(first.0, second, "the two documents have different artwork with the same local ID");
    assert!(app.session.set_active(0));

    let mut p = Panel::new(app, with_artwork);
    let from = p.rect("Dragged artwork").center();
    let to = p.rect("Existing Graphic").center();
    p.drag_hold_role("Dragged artwork", craft::ui::contract::Role::LIST_ITEM, to - from);
    assert!(drag::mark(p.ctx()).is_some(), "Graphics accepts the artwork before switching documents");
    assert!(p.app().session.set_active(1));
    p.frame();
    let carried = drag::active::<PanelDrag>(p.ctx());
    assert!(matches!(carried.as_deref(), Some(PanelDrag::Art { document, .. }) if *document == source));
    assert!(drag::mark(p.ctx()).is_none(), "Graphics withdraws the drop indicator when the artwork is foreign");
    p.release();
    assert_eq!(p.app().session.active().unwrap().doc.symbols.len(), 1, "the foreign drop adds no symbol from the active document's same-ID artwork");

    p.drag("Dragged artwork", "Existing Graphic", egui::Modifiers::NONE);
    assert_eq!(p.app().session.active().unwrap().doc.symbols.len(), 2, "a same-document drop still makes a graphic");
}

/// The picker writes to the objects selected when it opened, whatever is selected at its OK, and gives them all the
/// first object's color when OK leaves the opening color as it is. An object with a list of lights keeps the
/// single light's color it stores unused. A classic effect keeps its list when the picker colors a modern light.
#[test]
fn the_lights_color_picker_writes_to_the_objects_it_opened_for() {
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightColor": "#112233"}})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let add = |app: &mut VectorcraftApp, effect: &str, params: Value| {
        let id = app.run("shape.rectangle", json!({"x": 250, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": effect, "item": null, "params": params})).unwrap();
        id
    };
    let b = add(&mut app, "threeD.extrude", json!({"lightColor": "#445566"}));
    let c = add(&mut app, "threeD.extrude", json!({"lightColor": "#778899"}));
    let lights = json!([{"color": "#0000ff"}]);
    let listed = add(&mut app, "threeD.extrude", json!({"lightColor": "#aabbcc", "lights": lights}));
    let classic = add(&mut app, "threeD.classicExtrude", json!({"lights": lights}));
    app.run("select.set", json!({"ids": [a, b, listed]})).unwrap();
    let mut panel = with_dialogs(app, "lighting");
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("Mixed"));
    let picker = press_well(&mut panel, "Color");
    panel.app().run("select.set", json!({"ids": [c]})).unwrap();
    let history = undo_len(&panel.app());
    let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
    assert!(dialogs.with(|h| h.confirm_by_id(&ctx, picker)));
    panel.frame();
    panel.frame();
    let param = |panel: &crate::tests::panel_harness::Panel, id: u64, key: &str| {
        let app = panel.app();
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        node.appearance.effects[0].params[key].clone()
    };
    assert_eq!([a, b, c, listed].map(|id| param(&panel, id, "lightColor")), ["#112233", "#112233", "#778899", "#aabbcc"].map(|hex| json!(hex)));
    assert_eq!(undo_len(&panel.app()), history + 1);
    panel.app().run("select.set", json!({"ids": [a, b]})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#112233"));

    assert_eq!(param(&panel, listed, "lights"), lights);
    assert_eq!(param(&panel, classic, "lights"), lights);
    panel.app().run("select.set", json!({"ids": [listed, classic]})).unwrap();
    panel.frame();
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#ff8040", true);
    assert_eq!(param(&panel, listed, "lights"), json!([{"color": "#ff8040"}]));
    assert_eq!(param(&panel, classic, "lights"), lights);
}

/// With objects whose lights differ in Height, an arrow key that turns the light changes only
/// the Rotation, and each object keeps its own Height.
#[test]
fn a_key_leaves_the_other_setting_as_each_selected_effect_has_it() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightRotation": 0.0, "lightHeight": 20.0}})).unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightRotation": 0.0, "lightHeight": 40.0}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    *app.three_d_page_mut() = "lighting".into();
    let (app, mut fixture) = shown(app);
    let (_, at) = light(&fixture, 1);
    fixture.click(&at).key(egui::Key::ArrowLeft, egui::Modifiers::NONE);
    let settings = |id: u64| {
        let guard = app.borrow();
        let n = guard.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        let merged = vectorcraft_effects::merged_params("threeD.extrude", &n.appearance.effects[0].params);
        (merged["lightRotation"].as_f64().unwrap(), merged["lightHeight"].as_f64().unwrap())
    };
    assert_eq!((settings(a), settings(b)), ((1.0, 20.0), (1.0, 40.0)));
}

/// The rects of the controls named `name` of role `role` in the shown panel, in the tree's order.
fn rects(fixture: &Fixture, name: &str, role: craft::ui::contract::Role) -> Vec<egui::Rect> {
    let tree = fixture.tree();
    let keys = tree.keys().into_iter().filter(|key| tree.name_of(*key) == Some(name) && tree.role_of(*key) == Some(role));
    keys.filter_map(|key| fixture.target(key)).map(|target| target.rect).collect()
}

/// In the panel the selected light's color is on the light list's line, and Add Light, Delete Light and Move Light to
/// Back are on one line under it, in that order. A 3D (Classic) effect's lights have no color, so its list has no swatch.
#[test]
fn the_light_list_and_its_buttons_take_a_line_each_in_the_panel() {
    use craft::ui::contract::Role;
    for (id, colored) in [("threeD.extrude", true), ("threeD.classicExtrude", false)] {
        let mut app = app();
        let params = if colored { json!({}) } else { json!({"surface": "plastic"}) };
        app.run("effect.apply", json!({"effect": id, "item": null, "params": params})).unwrap();
        *app.three_d_page_mut() = "lighting".into();
        let (_app, mut fixture) = shown(app);
        fixture.room(egui::vec2(290.0, crate::tests::panel_harness::ROOM.y)).settle();
        let one = |name: &str, role: Role| {
            let found = rects(&fixture, name, role);
            assert_eq!(found.len(), 1, "{id}: one {name} of role {role:?}");
            found[0]
        };
        let list = one("Lights", Role::COMBO_BOX);
        let swatches = rects(&fixture, "Color", Role::COLOR_WELL);
        assert_eq!(swatches.len(), usize::from(colored), "{id}: the light's color");
        if let Some(swatch) = swatches.first() {
            assert!(swatch.y_range().contains(list.center().y), "{id}: the swatch {swatch:?} is on the line of the list {list:?}");
            assert!(swatch.left() >= list.right(), "{id}: the swatch {swatch:?} is after the list {list:?}");
        }
        let buttons = ["Add Light", "Delete Light", "Move Light to Back"].map(|name| one(name, Role::BUTTON));
        assert!(buttons[0].top() >= list.bottom(), "{id}: the buttons {buttons:?} are under the list {list:?}");
        for pair in buttons.windows(2) {
            assert!(pair[0].y_range().contains(pair[1].center().y), "{id}: the buttons share a line: {buttons:?}");
            assert!(pair[0].right() <= pair[1].left(), "{id}: the buttons are in order and apart: {buttons:?}");
        }
    }
}

/// The Object page of Extrude & Bevel (Classic) in the panel has Edit Bevels…, and no Map Art…, whose page only the
/// options dialog can leave.
#[test]
fn the_classic_object_page_in_the_panel_has_the_panels_buttons() {
    use craft::ui::contract::Role;
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null})).unwrap();
    *app.three_d_page_mut() = "object".into();
    let (_app, mut fixture) = shown(app);
    fixture.room(crate::tests::panel_harness::ROOM).settle();
    let shows = |name: &str| rects(&fixture, name, Role::BUTTON).len();
    assert_eq!((shows("Edit Bevels…"), shows("Map Art…")), (1, 0));
}

/// In a panel too narrow for a label, a slider and a number on one line, the labels go above their sliders and every
/// number field and button stays inside the panel.
#[test]
fn the_lighting_page_keeps_its_controls_inside_a_narrow_panel() {
    use craft::ui::contract::Role;
    let width = 200.0;
    let (_app, mut fixture) = lighting(json!({}));
    fixture.room(egui::vec2(width, crate::tests::panel_harness::ROOM.y)).settle();
    let left = rects(&fixture, "Add Light", Role::BUTTON).first().expect("Add Light").left();
    let named = [
        ("Color", Role::COLOR_WELL),
        ("Delete Light", Role::BUTTON),
        ("Move Light to Back", Role::BUTTON),
        ("Intensity", Role::SPIN_BUTTON),
        ("Rotation", Role::SPIN_BUTTON),
        ("Height", Role::SPIN_BUTTON),
        ("Softness", Role::SPIN_BUTTON),
        ("Ambient Light", Role::SPIN_BUTTON),
        ("Environment Rotation", Role::SPIN_BUTTON),
        ("Environment Intensity", Role::SPIN_BUTTON),
    ];
    for (name, role) in named {
        let rect = *rects(&fixture, name, role).first().unwrap_or_else(|| panic!("the panel shows {name}"));
        assert!(rect.left() >= left - 0.5 && rect.right() <= left + width + 0.5, "{name} at {rect:?} is inside the panel, {width} wide from {left}");
        if role == Role::SPIN_BUTTON {
            let label = *rects(&fixture, name, Role::LABEL).first().unwrap_or_else(|| panic!("{name} has a label"));
            assert!(label.bottom() <= rect.top() + 0.5, "{name}'s label {label:?} is above its field {rect:?}");
        }
    }
}

/// The lights' list, buttons and sphere are one group and the selected light's settings another, a stack gap apart;
/// the rows inside the first group are a row gap apart.
#[test]
fn the_light_settings_are_a_stack_gap_below_the_sphere() {
    let gaps = Rc::new(std::cell::Cell::new((0.0, 0.0)));
    let seen = Rc::clone(&gaps);
    Fixture::new(move |ui| {
        let gap = craft::ui::runtime::env::Env::of(ui).tokens.space.gap;
        seen.set((gap.row, gap.stack));
    })
    .frame(vec![]);
    let (row, stack) = gaps.get();
    assert!(row > 0.0 && stack > row, "the interface resolved its gaps: row {row}, stack {stack}");
    let (_app, fixture) = lighting(json!({}));
    let rect = |name: &str, role: craft::ui::contract::Role| *rects(&fixture, name, role).first().unwrap_or_else(|| panic!("the panel shows {name}"));
    let (sphere, button, settings) = (
        rect("Lights", craft::ui::contract::Role::GROUP),
        rect("Move Light to Back", craft::ui::contract::Role::BUTTON),
        rect("Light Settings", craft::ui::contract::Role::GROUP),
    );
    let below_sphere = settings.min.y - sphere.max.y;
    assert!((below_sphere - stack).abs() < 0.01, "the settings are {below_sphere} below the sphere, the stack gap is {stack}");
    let below_button = sphere.min.y - button.max.y;
    assert!((below_button - row).abs() < 0.01, "the sphere is {below_button} below the button, the row gap is {row}");
}

/// Raster Settings OK shows why a rendered image falls back to shaded faces at a higher resolution.
#[test]
fn raster_settings_rendered_warning_reaches_the_status_bar() {
    use craft::ui::dialog::dialog_id;

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 3000, "height": 3000})).unwrap()["id"].as_u64().unwrap();
    app.run(
        "effect.apply",
        json!({"effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered", "quality": "low", "resolution": 1}}}),
    )
    .unwrap();
    app.ui.status.clear();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    let (dialog, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog, "resolution", json!(2400))).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
    panel.frame();
    panel.frame();
    assert_eq!(render_of(&panel.app(), id)["resolution"].as_f64(), Some(2400.0));
    assert_eq!(panel.app().ui.status, vectorcraft_effects::rendered::TOO_LARGE);
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog, "resolution", json!(1))).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
    panel.frame();
    panel.frame();
    assert_eq!(render_of(&panel.app(), id)["resolution"].as_f64(), Some(1.0));
    assert_eq!(panel.app().ui.status, "", "a resolution that renders again clears the warning");
}

/// After an undo group that created the object Raster Settings opened on is canceled, OK keeps the
/// dialog open even when the same steps make an equal object with the same id again.
#[test]
fn raster_settings_ok_is_refused_after_a_canceled_undo_group() {
    use crate::tests::panel_harness::Panel;

    let (mut app, a, _) = two_renders();
    let make = |app: &mut VectorcraftApp| {
        let c = app.run("shape.rectangle", json!({"x": 500, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
        let render = json!({"mode": "rendered", "resolution": 150});
        app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"render": render}})).unwrap();
        c
    };
    app.session.begin_undo_group();
    let c = make(&mut app);
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    panel.app().session.end_undo_group(true);
    assert!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(c)).is_none());
    assert_eq!(make(&mut panel.app()), c, "the same steps make an object with the same id");
    assert_refused(&mut panel, a, c);
}

/// While a Shape Builder merge is computed on another thread, Raster Settings OK keeps the dialog
/// open and the merge pending, and leaves the render settings as they are.
#[test]
fn raster_settings_ok_is_refused_while_a_tool_edit_is_pending() {
    use craft::ui::dialog::{HeldOk, dialog_id};
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

    use crate::tests::panel_harness::Panel;

    let (mut app, a, b) = two_renders();
    let rects: Vec<u64> = (0..40)
        .map(|k| app.run("shape.rectangle", json!({"x": 1000 + k * 10, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap())
        .collect();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    {
        let mut app = panel.app();
        app.run("select.set", json!({"ids": rects})).unwrap();
        app.run("tool.select", json!({"tool": "shapeBuilder"})).unwrap();
        let view = app.view_info();
        let at = |kind| PointerEvent {
            kind,
            pos: craft_geom::Point::new(1015.0, 10.0),
            mods: Mods::default(),
            pressure: 1.0,
            backquote: false,
            pen: None,
        };
        crate::canvas::dispatch(&mut app, &at(PointerKind::Move), view);
        app.session.tool_poll(view, true).unwrap();
        crate::canvas::dispatch(&mut app, &at(PointerKind::Down), view);
        crate::canvas::dispatch(&mut app, &at(PointerKind::Up), view);
        assert!(app.session.tool_editing(), "the merge is being computed");
    }
    let history = undo_len(&panel.app());
    assert_refused(&mut panel, a, b);
    let dialog = dialog_id(super::raster::KIND);
    let refused = panel.app().dialogs().unwrap().with(|h| h.held_state(dialog));
    assert!(matches!(refused, Some(HeldOk::Refused(reason)) if format!("{reason:?}").contains("Finish the active edit first.")));
    assert!(panel.app().session.tool_editing(), "the merge stays pending");
    assert_eq!(undo_len(&panel.app()), history);
}

/// Raster Settings OK sets the objects the dialog opened on: an object selected after it opened
/// keeps its render settings.
#[test]
fn raster_settings_ok_keeps_the_objects_it_opened_on() {
    use craft::ui::dialog::dialog_id;

    use crate::tests::panel_harness::Panel;

    let (mut app, a, b) = two_renders();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let a_before = render_of(&app, a);
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    let (dialog, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog, "resolution", json!(300))).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
    panel.frame();
    panel.frame();
    assert_eq!(render_of(&panel.app(), a), a_before, "the object selected after the dialog opened keeps its settings");
    assert_eq!(render_of(&panel.app(), b)["resolution"].as_f64(), Some(300.0), "OK sets the object the dialog opened on");
}

/// After an Undo while Raster Settings is open, OK keeps the dialog open and changes nothing: the
/// objects it opened on may no longer be the ones with their ids.
#[test]
fn raster_settings_ok_is_refused_after_undo() {
    use crate::tests::panel_harness::Panel;

    let (mut app, a, b) = two_renders();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_refused(&mut panel, a, b);
}

/// An object locked while Raster Settings is open keeps its settings: OK keeps the dialog open.
#[test]
fn raster_settings_ok_is_refused_after_a_lock() {
    use crate::tests::panel_harness::Panel;

    let (mut app, a, b) = two_renders();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    panel.app().run("object.lock", json!({})).unwrap();
    assert_refused(&mut panel, a, b);
}

/// Raster Settings OK keeps another object's preview in progress and leaves its undo history unchanged.
#[test]
fn raster_settings_ok_is_refused_during_another_preview() {
    use craft::ui::dialog::{HeldOk, dialog_id};

    use crate::tests::panel_harness::Panel;

    let (mut app, a, b) = two_renders();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    panel.app().run("select.set", json!({"ids": [a]})).unwrap();
    let before = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().clone();
    panel.app().session.begin_interaction("Change fill").unwrap();
    panel.app().session.preview("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let preview = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).unwrap().clone();
    assert_ne!(preview, before, "the other object has a previewed edit");
    let history = undo_len(&panel.app());
    assert_refused(&mut panel, a, b);
    let dialog = dialog_id(super::raster::KIND);
    let refused = panel.app().dialogs().unwrap().with(|h| h.held_state(dialog));
    assert!(matches!(refused, Some(HeldOk::Refused(reason)) if format!("{reason:?}").contains("Finish the active edit first.")));
    assert_eq!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)), Some(&preview));
    assert!(panel.app().session.in_interaction(), "the other edit stays in progress");
    assert_eq!(undo_len(&panel.app()), history);
    panel.app().session.cancel_interaction().unwrap();
    assert_eq!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)), Some(&before));
}

/// Raster Settings, open, is given a resolution and OK: it stays open, and `a` and `b` keep their
/// render settings.
fn assert_refused(panel: &mut crate::tests::panel_harness::Panel, a: u64, b: u64) {
    use craft::ui::dialog::{HeldOk, dialog_id};

    use crate::tests::panel_harness::Panel;

    let (dialog, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    let renders = |panel: &Panel| {
        let app = panel.app();
        [render_of(&app, a), render_of(&app, b)]
    };
    let before = renders(panel);
    panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog, "resolution", json!(300))).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
    panel.frame();
    panel.frame();
    let refused = panel.app().dialogs().unwrap().with(|h| matches!(h.held_state(dialog), Some(HeldOk::Refused(_))));
    assert!(refused, "OK is refused and the dialog stays open");
    assert_eq!(renders(panel), before);
}

/// Two squares with Extrude & Bevel, `a` with the default render settings and `b` rendered at
/// High quality, 150 ppi, on white, selected `b` first. Returns the app and their ids.
fn two_renders() -> (VectorcraftApp, u64, u64) {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    let render = json!({"mode": "rendered", "quality": "high", "resolution": 150, "background": "white"});
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"render": render}})).unwrap();
    app.run("select.set", json!({"ids": [b, a]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects[0].0, b);
    (app, a, b)
}

/// Render Settings lists Wireframe, Rendered, the three qualities and Raster Settings…. A mode or
/// quality the selected objects hold differently shows no check; choosing one sets it on every
/// object in one undo step, and choosing what every object already holds records none.
#[test]
fn render_settings_menu_shows_a_mixed_selection_unchecked() {
    use craft::behavior::Mixed;

    use crate::tests::panel_harness::Panel;

    let (app, a, b) = two_renders();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    for name in ["Wireframe", "Rendered", "Low Quality", "Medium Quality", "High Quality", "Raster Settings…"] {
        assert!(panel.shows(name), "the menu lists {name}");
    }
    for name in ["Wireframe", "Rendered", "High Quality"] {
        assert_ne!(panel.toggled(name), Some(Mixed::Same(true)), "a mixed selection checks {name}");
    }
    let history = undo_len(&panel.app());
    panel.click("High Quality");
    assert_eq!(undo_len(&panel.app()), history + 1, "the choice is one undo step for the selection");
    for id in [a, b] {
        let render = render_of(&panel.app(), id);
        assert_eq!((render["mode"].as_str(), render["quality"].as_str()), (Some("rendered"), Some("high")), "{id}");
    }
    panel.click("Render Settings");
    assert_eq!(panel.toggled("Rendered"), Some(Mixed::Same(true)));
    assert_eq!(panel.toggled("High Quality"), Some(Mixed::Same(true)));
    panel.click("High Quality");
    assert_eq!(undo_len(&panel.app()), history + 1, "choosing what every object holds records no undo step");
}

/// Raster Settings… opens blank on the settings the selected objects hold differently, and OK
/// leaves those as each object has them. OK sets the edited settings on every object in one undo
/// step, and records none when every object already holds them.
#[test]
fn raster_settings_sets_resolution_and_background() {
    use craft::ui::dialog::dialog_id;
    use craft::ui::patterns::form_dialogs::HostedParamDialog;

    use crate::tests::panel_harness::Panel;

    let (app, a, b) = two_renders();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    let (id, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    let is_open = |panel: &Panel| panel.app().dialogs().is_some_and(|d| d.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).is_some()));
    let set = |panel: &Panel, key: &str, value: Value| panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
    let ok = |panel: &mut Panel| {
        panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        panel.frame();
        panel.frame();
    };
    let open = |panel: &mut Panel| {
        panel.click("Render Settings");
        panel.click("Raster Settings…");
        panel.frame();
        assert!(is_open(panel));
    };
    open(&mut panel);
    for name in ["Use Document Raster Effects Resolution", "Transparent", "White"] {
        assert!(panel.shows(name), "the dialog shows {name}");
    }
    // One object takes the document's resolution and the other 150 ppi. The switch and resolution
    // field are mixed, and neither background is picked.
    use craft::behavior::Mixed;
    let switch = panel.toggled("Use Document Raster Effects Resolution");
    assert!(!matches!(switch, Some(Mixed::Same(_))), "the switch shows {switch:?} for a mixed selection");
    for name in ["Transparent", "White"] {
        assert_ne!(panel.toggled(name), Some(Mixed::Same(true)), "{name} is shown picked for a mixed selection");
    }
    let role = craft::ui::contract::Role::SPIN_BUTTON;
    assert_eq!(panel.value_role("Resolution (ppi)", role).as_deref(), Some(""), "a mixed resolution field is blank");
    let history = undo_len(&panel.app());
    let renders = |panel: &Panel| {
        let app = panel.app();
        (render_of(&app, a), render_of(&app, b))
    };
    let before = renders(&panel);
    ok(&mut panel);
    assert!(!is_open(&panel));
    assert_eq!(undo_len(&panel.app()), history, "OK with every field blank changes nothing");
    assert_eq!(renders(&panel), before);
    open(&mut panel);
    set(&panel, "background", json!("white"));
    ok(&mut panel);
    assert_eq!(undo_len(&panel.app()), history + 1, "OK is one undo step for the selection");
    assert_eq!(render_of(&panel.app(), a).get("resolution"), None, "a blank resolution stays as the object has it");
    assert_eq!(render_of(&panel.app(), b)["resolution"], 150);
    for id in [a, b] {
        assert_eq!(render_of(&panel.app(), id)["background"], "white", "{id}");
    }
    open(&mut panel);
    set(&panel, "document", json!(false));
    set(&panel, "resolution", json!(300));
    ok(&mut panel);
    assert_eq!(undo_len(&panel.app()), history + 2);
    for id in [a, b] {
        assert_eq!(render_of(&panel.app(), id)["resolution"].as_f64(), Some(300.0), "{id}");
    }
    open(&mut panel);
    ok(&mut panel);
    assert_eq!(undo_len(&panel.app()), history + 2, "OK with what every object holds records no undo step");
    open(&mut panel);
    set(&panel, "document", json!(true));
    ok(&mut panel);
    for id in [a, b] {
        assert_eq!(render_of(&panel.app(), id)["resolution"], Value::Null, "{id}");
    }
}

/// Raster Settings… shows Color as RGB (in a CMYK document too, since the image is made in RGB),
/// Grayscale or Bitmap. OK sets the picked model on every object in one undo step; a model the
/// objects hold differently opens blank and stays as each object has it.
#[test]
fn raster_settings_sets_the_color_model() {
    use craft::ui::contract::Role;
    use craft::ui::dialog::dialog_id;
    use craft::ui::patterns::form_dialogs::HostedParamDialog;

    use crate::tests::panel_harness::Panel;

    let (app, a, b) = two_renders();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    let (id, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    let is_open = |panel: &Panel| panel.app().dialogs().is_some_and(|d| d.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).is_some()));
    let set = |panel: &Panel, key: &str, value: Value| panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
    let ok = |panel: &mut Panel| {
        panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        panel.frame();
        panel.frame();
    };
    let open = |panel: &mut Panel| {
        panel.click("Render Settings");
        panel.click("Raster Settings…");
        panel.frame();
        assert!(is_open(panel));
    };
    open(&mut panel);
    assert_eq!(panel.value_role("Color", Role::COMBO_BOX).as_deref(), Some("RGB"), "both objects take the document's color mode");
    let history = undo_len(&panel.app());
    set(&panel, "colorModel", json!("grayscale"));
    ok(&mut panel);
    assert!(!is_open(&panel));
    assert_eq!(undo_len(&panel.app()), history + 1, "OK is one undo step for the selection");
    for id in [a, b] {
        assert_eq!(render_of(&panel.app(), id)["colorModel"], "grayscale", "{id}");
    }
    open(&mut panel);
    assert_eq!(panel.value_role("Color", Role::COMBO_BOX).as_deref(), Some("Grayscale"));
    ok(&mut panel);
    assert_eq!(undo_len(&panel.app()), history + 1, "OK with what every object holds records no undo step");
    panel.app().run("select.set", json!({"ids": [b]})).unwrap();
    let mut bitmap = render_of(&panel.app(), b);
    bitmap["colorModel"] = json!("bitmap");
    panel.app().run("effect.setParams", json!({"index": 0, "item": null, "params": {"render": bitmap}})).unwrap();
    panel.app().run("select.set", json!({"ids": [b, a]})).unwrap();
    panel.frame();
    open(&mut panel);
    let shown = panel.value_role("Color", Role::COMBO_BOX).unwrap_or_default();
    assert!(!["RGB", "Grayscale", "Bitmap"].contains(&shown.as_str()), "a mixed color model shows {shown:?}");
    let history = undo_len(&panel.app());
    set(&panel, "background", json!("transparent"));
    ok(&mut panel);
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert_eq!(render_of(&panel.app(), a)["colorModel"], "grayscale", "a blank color model stays as each object has it");
    assert_eq!(render_of(&panel.app(), b)["colorModel"], "bitmap");
    panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    panel.frame();
    open(&mut panel);
    set(&panel, "colorModel", json!("document"));
    panel.frame();
    assert_eq!(panel.value_role("Color", Role::COMBO_BOX).as_deref(), Some("RGB"), "the image is made in RGB in a CMYK document");
    ok(&mut panel);
    for id in [a, b] {
        assert_eq!(render_of(&panel.app(), id)["colorModel"], "document", "{id}");
    }
}
