//! The 3D and Materials panel drawn headless: its Window menu entry, the object types applying or
//! changing a 3D effect, the dialogs' controls for the applied effect, and one undo step for a
//! drag or a typed value.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;

use craft::behavior::{CancelReason, EditEvent, GestureId, Mixed};
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::ShowContainer as _;
use craft::ui::patterns::form_dialogs::DialogFields;
use craft::ui::testing::Fixture;
use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;

use super::{Target, apply, changed_settings, drafting, handles, send, set_type, show, target};
use crate::dialogs::form;
use crate::panels::Live;
use crate::tests_labels::painted_text;
use crate::{Services, VectorcraftApp};

/// An app with a selected blue square.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", json!({"color": "#338ad6"})).unwrap();
    app
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn effect(app: &VectorcraftApp) -> (String, Value) {
    let t = target(app).unwrap();
    (t.effect, t.params)
}

/// The gesture the tests' edit streams run in.
const GESTURE: GestureId = GestureId::new(1);

/// The panel's values as its rows hold them: the first selected effect's settings with `changes` applied.
fn whole(app: &VectorcraftApp, changes: &[(&str, Value)]) -> DialogFields {
    let t = target(app).unwrap();
    let mut settings = vectorcraft_effects::merged_params(&t.effect, &t.params).as_object().cloned().unwrap();
    settings.extend(changes.iter().map(|(key, value)| (key.to_string(), value.clone())));
    form::fields_of(&super::rows(app, &t).0, &settings)
}

/// The first selected effect's settings with the keys the selected effects disagree on marked mixed, and the same
/// settings as JSON, where a mixed key is absent.
fn mixed_settings(app: &VectorcraftApp) -> (DialogFields, Map<String, Value>) {
    let mut fields = whole(app, &[]);
    super::mark_mixed(app, &mut fields);
    let settings = form::json_of(&super::rows(app, &target(app).unwrap()).0, &fields);
    (fields, settings)
}

/// One pass of the panel's rows that reports `event`, over the values `input` they were shown with.
fn pass(app: &mut VectorcraftApp, input: &DialogFields, event: EditEvent<DialogFields>) {
    let params = super::rows(app, &target(app).unwrap()).0;
    apply(app, &params, input, &event.into());
}

/// A gesture `id` begins on the panel's current values; returns them.
fn begin(app: &mut VectorcraftApp, id: GestureId) -> DialogFields {
    let before = whole(app, &[]);
    pass(app, &before, EditEvent::begin(id, Mixed::Same(before.clone()), super::LABEL.into(), None));
    before
}

/// Gesture `id` proposes the panel's values with `changes`.
fn update(app: &mut VectorcraftApp, id: GestureId, changes: &[(&str, Value)]) {
    let (input, value) = (whole(app, &[]), whole(app, changes));
    pass(app, &input, EditEvent::update(id, value));
}

/// Gesture `id` commits the panel's values as they stand.
fn commit(app: &mut VectorcraftApp, id: GestureId, before: DialogFields) {
    let after = whole(app, &[]);
    pass(app, &after.clone(), EditEvent::commit(id, Mixed::Same(before), after));
}

/// `app` drawn by the panel in a trial that runs frame by frame, and the handle the trial reads the app through.
fn shown(app: VectorcraftApp) -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
    let app = Rc::new(RefCell::new(app));
    let drawn = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| show(&mut drawn.borrow_mut(), ui));
    fixture.settle();
    (app, fixture)
}

#[test]
fn an_object_type_applies_its_effect_then_changes_it_in_place() {
    let mut app = app();
    let history = undo_len(&app);
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(effect(&app).0, "threeD.extrude");
    assert_eq!(undo_len(&app), history + 1);
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"rotationX": 15.0, "depth": 70.0}})).unwrap();
    for (kind, id) in [("inflate", "threeD.inflate"), ("revolve", "threeD.revolve"), ("plane", "threeD.rotate"), ("extrude", "threeD.extrude")] {
        let history = undo_len(&app);
        set_type(&mut app, kind).unwrap();
        let (now, params) = effect(&app);
        assert_eq!(now, id);
        assert_eq!(params["rotationX"], 15.0, "{kind}");
        assert_eq!(undo_len(&app), history + 1, "{kind}");
        // The object keeps one effect: the type changed in place.
        assert_eq!(app.session.active().unwrap().doc.node(app.session.active().unwrap().selection.objects[0]).unwrap().appearance.effects.len(), 1);
    }
    // The type it already has runs nothing.
    let history = undo_len(&app);
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(undo_len(&app), history);
    assert!(set_type(&mut app, "cube").unwrap_err().contains("must be one of plane, extrude, revolve, inflate"));
    assert_eq!(undo_len(&app), history);
}

/// #14013: switching object types remembers each type's settings. Extrude's depth and bevel
/// come back after a round trip through Plane, while the shared rotation stays as Plane left it.
#[test]
fn switching_object_types_remembers_each_types_settings() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 70.0, "bevel": "rounded", "rotationX": 15.0}})).unwrap();
    let history = undo_len(&app);
    set_type(&mut app, "plane").unwrap();
    assert_eq!(effect(&app).0, "threeD.rotate");
    assert_eq!(undo_len(&app), history + 1, "the switch is one undo step");
    // The shared rotation moves on Plane: switching back must keep Plane's value, not Extrude's.
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"rotationX": 40.0}})).unwrap();
    // Undoing and redoing back across the type switch keeps Extrude's remembered settings.
    app.run("edit.undo", json!({})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(effect(&app).0, "threeD.extrude");
    app.run("edit.redo", json!({})).unwrap();
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(effect(&app).0, "threeD.rotate");
    let history = undo_len(&app);
    set_type(&mut app, "extrude").unwrap();
    let (id, params) = effect(&app);
    assert_eq!(id, "threeD.extrude");
    assert_eq!(undo_len(&app), history + 1, "the switch back is one undo step");
    let merged = vectorcraft_effects::merged_params(&id, &params);
    assert_eq!(merged["depth"], json!(70.0), "extrude's depth comes back");
    assert_eq!(merged["bevel"], json!("rounded"), "extrude's bevel comes back");
    assert_eq!(merged["rotationX"], json!(40.0), "the shared rotation stays as Plane left it");
}

/// #14013: an object that never had the destination type takes its defaults, not another
/// object's remembered settings.
#[test]
fn switching_types_does_not_share_settings_between_objects() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 70.0}})).unwrap();
    set_type(&mut app, "plane").unwrap();
    // A second object that was never extruded takes Extrude's defaults.
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    let params_of = |app: &VectorcraftApp, id: u64| {
        let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        vectorcraft_effects::merged_params(&n.appearance.effects[0].id, &n.appearance.effects[0].params)
    };
    assert_eq!(params_of(&app, b)["depth"], json!(50.0), "the new object takes the defaults");
    // The first object still brings back its own depth.
    app.run("select.set", json!({"ids": [a]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(params_of(&app, a)["depth"], json!(70.0), "the first object's depth comes back");
}

/// #14013: two selected objects with different depths each bring back their own.
#[test]
fn switching_types_remembers_each_selected_objects_settings() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 70.0}})).unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 90.0}})).unwrap();
    let params_of = |app: &VectorcraftApp, id: u64| {
        let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        vectorcraft_effects::merged_params(&n.appearance.effects[0].id, &n.appearance.effects[0].params)
    };
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let history = undo_len(&app);
    set_type(&mut app, "plane").unwrap();
    assert_eq!(undo_len(&app), history + 1, "the switch is one undo step");
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(undo_len(&app), history + 2, "the switch back is one undo step");
    assert_eq!(params_of(&app, a)["depth"], json!(70.0), "the first object's depth comes back");
    assert_eq!(params_of(&app, b)["depth"], json!(90.0), "the second object's depth comes back");
}

/// #14013: deleting a mapped symbol does not block switching back to the type that used it.
/// Graphics stay with the conversion, so they are not seeded from the remembered settings: the
/// side graphic Plane drops is not seeded back onto Extrude once its symbol is gone.
#[test]
fn switching_types_after_a_mapped_symbol_is_deleted() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic", "face": "side"})).unwrap();
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(1));
    set_type(&mut app, "plane").unwrap();
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(0), "plane drops the side graphic");
    app.run("symbol.delete", json!({"name": "Graphic"})).unwrap();
    let history = undo_len(&app);
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(effect(&app).0, "threeD.extrude");
    assert_eq!(undo_len(&app), history + 1, "the switch back is one undo step");
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(0), "the deleted graphic is not seeded back");
}

/// #14013: removing a converted 3D effect (whether replaced by a new one at the same position or
/// undone back) does not seed the effect with the removed effect's remembered settings.
#[test]
fn removing_and_replacing_a_3d_effect_does_not_seed_removed_settings() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 70.0}})).unwrap();
    set_type(&mut app, "plane").unwrap();
    app.run("effect.remove", json!({"index": 0, "item": null})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.rotate", "item": null})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    let (id, params) = effect(&app);
    assert_eq!(id, "threeD.extrude");
    let merged = vectorcraft_effects::merged_params(&id, &params);
    assert_eq!(merged["depth"], json!(50.0), "replacement effect takes default depth, not removed effect's 70");

    // Removing without replacing and undoing the removal keeps the entry cleared.
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"depth": 70.0}})).unwrap();
    set_type(&mut app, "plane").unwrap();
    app.run("effect.remove", json!({"index": 0, "item": null})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(effect(&app).0, "threeD.rotate");
    set_type(&mut app, "extrude").unwrap();
    let (id, params) = effect(&app);
    let merged = vectorcraft_effects::merged_params(&id, &params);
    assert_eq!(merged["depth"], json!(50.0), "undone removal keeps the cache cleared and uses default depth");
}

/// In a panel too narrow for the four object types, the More tabs menu applies the type that does not fit.
#[test]
fn the_more_tabs_menu_applies_an_object_type_that_does_not_fit() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let history = undo_len(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.pick_hidden_tab("Inflate");
    assert_eq!(effect(&panel.app()).0, "threeD.inflate");
    assert_eq!(undo_len(&panel.app()), history + 1);
}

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

#[test]
fn a_drag_ends_when_the_selection_goes_away() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let ctx = crate::testing::ui_context();
    let history = undo_len(&app);
    begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(90.0))]);
    assert!(app.session.in_interaction());
    app.session.active_mut().unwrap().selection.objects.clear();
    ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui)).textures_delta.clear();
    assert!(!app.session.in_interaction());
    assert_eq!(undo_len(&app), history + 1);
}

/// Render Settings › Wireframe: shown for the panel's four effects, it sets `render.mode` on every
/// selected 3D effect that takes it in one undo step, the type switch keeps it, and choosing it
/// again draws the shaded surface. A 3D (Classic) effect beside them is left as it is, and the
/// menu is not shown for it alone.
#[test]
fn render_settings_wireframe_turns_the_mode_on_and_off_for_the_selection() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    assert!(painted_text(&mut app, show).contains("Render Settings"));
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.revolve", "item": null})).unwrap();
    let c = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null})).unwrap();
    let mode = |app: &VectorcraftApp, id: u64| {
        let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        n.appearance.effects[0].params.get("render").and_then(|r| r.get("mode")).and_then(Value::as_str).map(str::to_string)
    };
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    let history = undo_len(&app);
    super::set_wireframe(&mut app, true);
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!((mode(&app, a).as_deref(), mode(&app, b).as_deref()), (Some("wireframe"), Some("wireframe")));
    assert_eq!(mode(&app, c), None, "the classic effect takes no render settings");
    assert!(super::wireframe_on(&target(&app).unwrap()));
    // The object type changes in place and keeps the mode.
    app.run("select.set", json!({"ids": [a]})).unwrap();
    set_type(&mut app, "inflate").unwrap();
    assert_eq!(mode(&app, a).as_deref(), Some("wireframe"));
    let history = undo_len(&app);
    super::set_wireframe(&mut app, false);
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(mode(&app, a).as_deref(), Some("shaded"));
    assert!(!super::wireframe_on(&target(&app).unwrap()));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(mode(&app, a).as_deref(), Some("wireframe"));
    // The 3D (Classic) effect alone has no Render Settings.
    app.run("select.set", json!({"ids": [c]})).unwrap();
    assert!(!painted_text(&mut app, show).contains("Render Settings"));
}

/// Render Settings is shown while any selected object's 3D effect takes it, whichever object was
/// selected first: a 3D (Classic) effect or a plain path beside one that takes it does not hide
/// the menu.
#[test]
fn render_settings_shows_for_a_mixed_selection_in_either_order() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightColor": "#112233"}})).unwrap();
    let c = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null})).unwrap();
    let p = app.run("shape.rectangle", json!({"x": 250, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    for ids in [[a, c], [c, a], [a, p], [p, a]] {
        app.run("select.set", json!({ "ids": ids })).unwrap();
        assert!(painted_text(&mut app, show).contains("Render Settings"), "{ids:?}");
        let mut fields = DialogFields::default();
        super::mark_mixed(&app, &mut fields);
        assert!(!fields.is_mixed("lightColor"), "{ids:?}");
    }
}

/// Render Settings › Rendered and its qualities: each sets `render` on the selection in one undo
/// step, and turning Wireframe on keeps the chosen quality.
#[test]
fn render_settings_rendered_sets_the_mode_and_quality() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let render = |app: &VectorcraftApp| target(app).unwrap().params.get("render").cloned().unwrap_or(Value::Null);
    let history = undo_len(&app);
    super::set_render(&mut app, "rendered", None);
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(render(&app)["mode"], "rendered");
    super::set_render(&mut app, "rendered", Some("high"));
    assert_eq!((render(&app)["mode"].as_str(), render(&app)["quality"].as_str()), (Some("rendered"), Some("high")));
    super::set_wireframe(&mut app, true);
    assert_eq!((render(&app)["mode"].as_str(), render(&app)["quality"].as_str()), (Some("wireframe"), Some("high")));
    assert!(painted_text(&mut app, show).contains("Render Settings"));
    // Each selected object keeps its own other render settings.
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"render": {"mode": "shaded", "background": "white"}}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    super::set_render(&mut app, "rendered", Some("low"));
    let of = |app: &VectorcraftApp, id: u64| {
        let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().clone();
        n.appearance.effects[0].params["render"].clone()
    };
    assert_eq!(of(&app, a), json!({"mode": "rendered", "quality": "low"}));
    assert_eq!(of(&app, b), json!({"mode": "rendered", "quality": "low", "background": "white"}));
}

#[test]
fn a_drag_previews_and_records_one_undo_step_when_released() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let history = undo_len(&app);
    let before = begin(&mut app, GESTURE);
    for depth in [60.0, 80.0, 120.0] {
        update(&mut app, GESTURE, &[("depth", json!(depth))]);
        assert_eq!(effect(&app).1["depth"], depth);
    }
    // Another setting in the same drag keeps the earlier one.
    update(&mut app, GESTURE, &[("twist", json!(45.0))]);
    assert_eq!(effect(&app).1["depth"], 120.0);
    assert_eq!(undo_len(&app), history);
    // The gesture commits what it previewed.
    commit(&mut app, GESTURE, before);
    assert_eq!(undo_len(&app), history + 1);
    let (_, params) = effect(&app);
    assert_eq!((params["depth"].as_f64(), params["twist"].as_f64()), (Some(120.0), Some(45.0)));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(effect(&app).1["depth"], 50.0);
    // A typed value is one undo step at once.
    send(&mut app, Map::from_iter([("taper".to_string(), json!(60.0))]), Live::Released);
    assert_eq!(effect(&app).1["taper"], 60.0);
    assert_eq!(undo_len(&app), history + 1);
    // Nothing changed and no drag: nothing runs.
    send(&mut app, Map::new(), Live::Released);
    assert_eq!(undo_len(&app), history + 1);
}

/// The canvas draws rendered 3D effects at draft quality only while a drag previews a change: not
/// before the value moves, nor once it is back where it began, released, canceled or its control went away.
#[test]
fn a_drag_drafts_rendered_3d_only_while_it_previews_a_change() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    assert!(!drafting(&app), "no drag");
    let before = begin(&mut app, GESTURE);
    assert!(!drafting(&app), "a drag that changed nothing yet");
    update(&mut app, GESTURE, &[("depth", json!(80.0))]);
    assert!(drafting(&app), "a drag previewing a change");
    update(&mut app, GESTURE, &[("depth", json!(50.0))]);
    assert!(!drafting(&app), "a drag back where it began");
    update(&mut app, GESTURE, &[("depth", json!(90.0))]);
    assert!(drafting(&app), "a drag previewing a change again");
    commit(&mut app, GESTURE, before);
    assert!(!drafting(&app), "a released drag");
    let before = begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(70.0))]);
    assert!(drafting(&app), "a second drag");
    pass(&mut app, &before, EditEvent::cancel(GESTURE, CancelReason::Escape, None));
    assert!(!drafting(&app), "a canceled drag");
    assert_eq!(effect(&app).1["depth"], 90.0, "the cancel restores the value");
    // The panel closing or showing another page during a drag removes the control: the drag ends with what it
    // previewed, as one undo step.
    begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(60.0))]);
    assert!(drafting(&app), "a third drag");
    let history = undo_len(&app);
    super::end_removed(&mut app, &[GESTURE]);
    assert!(!drafting(&app) && !app.session.in_interaction(), "a drag whose control went away");
    assert_eq!((effect(&app).1["depth"].as_f64(), undo_len(&app)), (Some(60.0), history + 1), "the removed drag keeps its value as one step");
}

/// A bevel shape highlighted with the arrow keys leaves the effect as it was, Escape closes the list with nothing
/// changed, and the shape chosen with Enter applies in one undo step.
#[test]
fn a_highlighted_bevel_shape_applies_only_once_it_is_chosen() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let mut panel = Panel::new(app, show);
    let state = |panel: &Panel| {
        let app = panel.app();
        (effect(&app).1, undo_len(&app))
    };
    let before = state(&panel);
    panel.click_role("Bevel Shape", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), before, "a highlighted bevel shape changes nothing");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), before, "Escape leaves the effect as it was");
    panel.click_role("Bevel Shape", Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    let (params, undo) = state(&panel);
    assert_ne!(params["bevel"], before.0["bevel"], "Enter applies the chosen bevel shape");
    assert_eq!(undo, before.1 + 1, "the choice is one undo step");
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
    app.three_d.page = "rotation".into();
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
        app.three_d.page = "rotation".into();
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

#[test]
fn a_change_reaches_each_selected_3d_effect_and_no_other_effect() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    // A second object with Inflate after a drop shadow, a third with only a drop shadow.
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow", "item": null})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.inflate", "item": null})).unwrap();
    let c = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "stylize.dropShadow", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    let shadow = |app: &VectorcraftApp, id: u64| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params.clone()
    };
    let (b_shadow, c_shadow) = (shadow(&app, b), shadow(&app, c));
    let history = undo_len(&app);
    // `bevel` is an Extrude & Bevel setting only; `depth` both effects take.
    send(&mut app, Map::from_iter([("depth".to_string(), json!(75.0)), ("bevel".to_string(), json!("classic"))]), Live::Dragging);
    send(&mut app, Map::new(), Live::Released);
    assert_eq!(undo_len(&app), history + 1);
    let st = app.session.active().unwrap();
    let fx = |id: u64| st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects.clone();
    assert_eq!(fx(a)[0].params["depth"], 75.0);
    assert_eq!(fx(a)[0].params["bevel"], "classic");
    assert_eq!(fx(b)[1].params["depth"], 75.0);
    assert!(fx(b)[1].params.get("bevel").is_none());
    assert_eq!(fx(b)[0].params, b_shadow);
    assert_eq!(fx(c)[0].params, c_shadow);
}

/// A custom bevel picked in the panel sends its name and points with `bevel`, to the effects that
/// take a bevel only, and another custom bevel replaces them.
#[test]
fn a_custom_bevel_sends_its_name_and_points() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.inflate", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let pick = |name: &str, points: Value| {
        Map::from_iter([
            ("bevel".to_string(), json!("custom")),
            (vectorcraft_effects::BEVEL_NAME.to_string(), json!(name)),
            (vectorcraft_effects::BEVEL_PROFILE.to_string(), points),
        ])
    };
    let notch = json!([[0.0, 0.0], [0.2, 0.6], [0.7, 0.4], [1.0, 1.0]]);
    send(&mut app, pick("Notch", notch.clone()), Live::Released);
    let fx = |app: &VectorcraftApp, id: u64| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params.clone()
    };
    let p = fx(&app, a);
    assert_eq!(
        (&p["bevel"], &p[vectorcraft_effects::BEVEL_NAME], &p[vectorcraft_effects::BEVEL_PROFILE]),
        (&json!("custom"), &json!("Notch"), &notch)
    );
    assert!(fx(&app, b).get(vectorcraft_effects::BEVEL_PROFILE).is_none());
    let steps = json!([[0.0, 0.0], [0.0, 0.5], [0.5, 0.5], [0.5, 1.0], [1.0, 1.0]]);
    send(&mut app, pick("Steps", steps.clone()), Live::Released);
    let p = fx(&app, a);
    assert_eq!((&p[vectorcraft_effects::BEVEL_NAME], &p[vectorcraft_effects::BEVEL_PROFILE]), (&json!("Steps"), &steps));
}

/// With one Extrude & Bevel on a custom bevel and one without, picking that custom bevel sends its
/// name and points too, though the form already held them, so both effects take it.
#[test]
fn a_custom_bevel_picked_for_a_mixed_selection_reaches_every_effect() {
    let mut app = app();
    let notch = json!([[0.0, 0.0], [0.2, 0.6], [0.7, 0.4], [1.0, 1.0]]);
    let custom = json!({"bevel": "custom", "bevelName": "Notch", "bevelProfile": notch});
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": custom})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let (marked, mut fields) = mixed_settings(&app);
    assert!(marked.is_mixed("bevel"));
    assert_eq!(fields[vectorcraft_effects::BEVEL_NAME], json!("Notch"));
    let before = Value::Object(fields.clone());
    fields.insert("bevel".into(), json!("custom"));
    let changed = changed_settings(&before, &Value::Object(fields));
    assert_eq!(Value::Object(changed.clone()), json!({"bevel": "custom", "bevelName": "Notch", "bevelProfile": notch}));
    send(&mut app, changed, Live::Released);
    let st = app.session.active().unwrap();
    for id in [a, b] {
        let p = &st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params;
        assert_eq!((&p["bevel"], &p[vectorcraft_effects::BEVEL_PROFILE]), (&json!("custom"), &notch), "{id}");
    }
}

/// Two custom bevels the bevels file does not list: the mixed selection unsets the shown points,
/// and Bevel Shape still lists the first effect's own bevel, which then reaches both effects.
#[test]
fn a_mixed_selection_still_lists_the_first_effects_own_custom_bevel() {
    use crate::dialogs::revolve::bevel_options;
    let mut app = app();
    let notch = json!([[0.0, 0.0], [0.2, 0.6], [0.7, 0.4], [1.0, 1.0]]);
    let steps = json!([[0.0, 0.0], [0.0, 0.5], [0.5, 0.5], [0.5, 1.0], [1.0, 1.0]]);
    let custom = |name: &str, points: &Value| json!({"bevel": "custom", "bevelName": name, "bevelProfile": points});
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": custom("Notch", &notch)})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": custom("Steps", &steps)})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let first = target(&app).map(|t| vectorcraft_effects::merged_params(&t.effect, &t.params)).unwrap().as_object().cloned().unwrap();
    let (marked, mut fields) = mixed_settings(&app);
    assert!(marked.is_mixed(vectorcraft_effects::BEVEL_PROFILE));
    // The panel lists the bevels from the first effect's own settings ([`super::rows`]).
    let (options, builtin) = bevel_options(&app, &first, "threeD.extrude");
    assert_eq!(options.len(), builtin + 1);
    let (label, value, picked) = options[builtin].clone();
    assert_eq!((label.as_str(), value), ("Notch", json!("custom")));
    let (name, points) = picked.unwrap();
    assert_eq!(points, notch);
    // Picking it sends the whole bevel to both effects.
    let before = Value::Object(fields.clone());
    fields.insert(vectorcraft_effects::BEVEL_NAME.into(), json!(name));
    fields.insert(vectorcraft_effects::BEVEL_PROFILE.into(), points);
    send(&mut app, changed_settings(&before, &Value::Object(fields)), Live::Released);
    let st = app.session.active().unwrap();
    for id in [a, b] {
        let p = &st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params;
        assert_eq!((&p[vectorcraft_effects::BEVEL_NAME], &p[vectorcraft_effects::BEVEL_PROFILE]), (&json!("Notch"), &notch), "{id}");
    }
}

/// An effect's own custom bevel named like a bevel of the bevels file with other points is listed
/// under its own label, so Bevel Shape does not show two entries of one name.
#[test]
fn an_own_custom_bevel_named_like_a_file_bevel_gets_its_own_label() {
    use crate::dialogs::revolve::bevel_options;
    let dir = std::env::temp_dir().join(format!("vectorcraft-ui-bevels-own-label-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = app();
    app.session.attach_bevels_file(dir.join(vectorcraft_engine::cmd::bevels::FILE_NAME).to_string_lossy().to_string());
    app.run("threeD.bevels.edit", json!({})).unwrap();
    let file = app.session.bevels.get("Example Bevel").unwrap().profile_json();
    let other = json!([[0.0, 0.0], [0.5, 0.5], [1.0, 1.0]]);
    assert_ne!(file, other);
    let fields = json!({"bevel": "custom", "bevelName": "Example Bevel", "bevelProfile": other}).as_object().cloned().unwrap();
    let (options, builtin) = bevel_options(&app, &fields, "threeD.extrude");
    let _ = std::fs::remove_dir_all(&dir);
    let labels: Vec<&str> = options[builtin..].iter().map(|(l, _, _)| l.as_str()).collect();
    assert_eq!(labels, ["Example Bevel", "Example Bevel (document)"]);
    assert_eq!(options[builtin + 1].2, Some(("Example Bevel".to_string(), other)));
}

#[test]
fn the_panel_finds_a_3d_effect_on_a_fill() {
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.inflate", "item": 0})).unwrap();
    let t = target(&app).unwrap();
    assert_eq!((t.item, t.index, t.effect.as_str()), (Some(0), 0, "threeD.inflate"));
    set_type(&mut app, "extrude").unwrap();
    assert_eq!(target(&app).map(|t: Target| (t.item, t.effect)), Some((Some(0), "threeD.extrude".to_string())));
}

#[test]
fn settings_the_selected_effects_disagree_on_are_unset_so_a_reset_reaches_them_all() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"depth": 80.0}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let (marked, mut fields) = mixed_settings(&app);
    assert!(marked.is_mixed("depth"));
    assert!(!marked.is_mixed("twist"));
    assert_eq!(fields["twist"], 0.0);
    // Resetting Depth to its default (the first object's value) is a change for both objects.
    let before = Value::Object(fields.clone());
    fields.insert("depth".into(), json!(50.0));
    let changed = changed_settings(&before, &Value::Object(fields));
    assert_eq!(Value::Object(changed.clone()), json!({"depth": 50.0}));
    send(&mut app, changed, Live::Released);
    let st = app.session.active().unwrap();
    for id in [a, b] {
        assert_eq!(st.doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["depth"], 50.0);
    }
}

#[test]
fn a_light_list_edit_reaches_only_the_objects_with_the_same_lights() {
    let mut app = app();
    let two = json!([{"color": "#ff8040"}, {"color": "#4080ff", "rotation": -35.0}]);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": two}})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let add = |app: &mut VectorcraftApp, x: f64, lights: Value| {
        let id = app.run("shape.rectangle", json!({"x": x, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": lights}})).unwrap();
        id
    };
    let b = add(&mut app, 50.0, json!([{"color": "#00ff00"}]));
    let c = add(&mut app, 200.0, two.clone());
    app.run("select.set", json!({"ids": [a, b, c]})).unwrap();
    let lights = |app: &VectorcraftApp, id: u64| {
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["lights"].clone()
    };
    let b_before = lights(&app, b);
    let three = json!([{"color": "#ff8040"}, {"color": "#4080ff", "rotation": -35.0}, {"color": "#ffffff", "rotation": 0.0, "height": 90.0}]);
    let history = undo_len(&app);
    send(&mut app, Map::from_iter([("lights".to_string(), three.clone())]), Live::Released);
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(lights(&app, a).as_array().map(Vec::len), Some(3));
    assert_eq!(lights(&app, c), lights(&app, a));
    assert_eq!(lights(&app, b), b_before);
}

#[test]
fn a_drag_keeps_its_objects_and_a_new_selection_starts_a_new_step() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0];
    set_type(&mut app, "extrude").unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let b = vectorcraft_doc::NodeId(b);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let history = undo_len(&app);
    begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(90.0))]);
    // The selection changes during the drag: the drag on `a` is committed, and `b` starts its own.
    app.session.active_mut().unwrap().selection.objects = vec![b];
    let second = GESTURE.next();
    let before = begin(&mut app, second);
    update(&mut app, second, &[("depth", json!(70.0))]);
    commit(&mut app, second, before);
    let depth = |app: &VectorcraftApp, id| app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0].params["depth"].clone();
    assert_eq!(depth(&app, a), 90.0);
    assert_eq!(depth(&app, b), 70.0);
    assert_eq!(undo_len(&app), history + 2);
}

#[test]
fn a_light_drag_keeps_the_objects_whose_lights_matched_when_it_started() {
    let mut app = app();
    let one = |color: &str| json!([{"color": color}]);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": one("#ff0000")}})).unwrap();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": one("#00ff00")}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let before = begin(&mut app, GESTURE);
    // The first object's list passes through the second's value during the drag.
    update(&mut app, GESTURE, &[("lights", one("#00ff00"))]);
    update(&mut app, GESTURE, &[("lights", one("#0000ff"))]);
    commit(&mut app, GESTURE, before);
    let lights =
        |id: u64| app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["lights"].clone();
    assert_eq!(lights(a), one("#0000ff"));
    assert_eq!(lights(b), one("#00ff00"));
}

#[test]
fn a_drag_ends_when_the_panel_is_no_longer_drawn() {
    let mut app = app();
    set_type(&mut app, "extrude").unwrap();
    let ctx = crate::testing::ui_context();
    let history = undo_len(&app);
    begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(90.0))]);
    // A pass that draws the panel keeps the gesture.
    ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui)).textures_delta.clear();
    assert!(app.session.in_interaction());
    // The first pass that does not draw it ends the gesture with `Cancel { Removed }`, which commits what was previewed.
    let input = whole(&app, &[]);
    pass(&mut app, &input, EditEvent::cancel(GESTURE, CancelReason::Removed, None));
    assert!(!app.session.in_interaction());
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(effect(&app).1["depth"], 90.0);
}

/// The panel's controls, drawn once with the accessibility tree on.
fn controls(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<egui::accesskit::Node> {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
    out.textures_delta.clear();
    out.platform_output.accesskit_update.map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default()
}

/// The control named `label`: a row's side label carries the same name, in no set order among the nodes.
fn named<'a>(nodes: &'a [egui::accesskit::Node], label: &str) -> &'a egui::accesskit::Node {
    nodes.iter().find(|n| n.role() != egui::accesskit::Role::Label && n.label() == Some(label)).unwrap_or_else(|| panic!("no {label:?}"))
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

/// The app with a graphic "Graphic" made from a red square beside the blue one, and the blue square
/// selected with Extrude & Bevel straight on; a context whose panel shows the Materials tab.
fn materials_app() -> (VectorcraftApp, egui::Context) {
    let mut app = app();
    let square = app.session.active().unwrap().selection.objects[0].0;
    let red = app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    assert_eq!(app.run("threeD.addGraphic", json!({"ids": [red]})).unwrap()["name"], "Graphic");
    app.run("select.set", json!({"ids": [square]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}})).unwrap();
    let ctx = crate::testing::ui_context();
    app.three_d.page = "materials".into();
    (app, ctx)
}

fn graphics(app: &VectorcraftApp) -> Value {
    effect(app).1.get("graphics").cloned().unwrap_or(Value::Null)
}

#[test]
fn effect_menu_materials_opens_and_focuses_the_materials_page() {
    let (mut app, ctx) = materials_app();
    ctx.enable_accesskit();
    let entry = crate::menus::menu_entries(&app)
        .into_iter()
        .find(|entry| entry.path == ["Effect", "3D and Materials"] && entry.label == "Materials…")
        .expect("Materials menu entry");
    assert!(entry.enabled);
    let command = entry.command.as_deref().expect("Materials command");
    let history = undo_len(&app);

    for _ in 0..2 {
        app.three_d.page = "rotation".into();
        app.run(command, entry.params.clone()).unwrap();
        assert!(crate::panel_docking::visible(&app, super::ID));
        assert_eq!(app.three_d.page, "materials");
    }
    named(&controls(&mut app, &ctx), "Add as Single Graphic");
    assert_eq!(undo_len(&app), history);

    app.run("shape.rectangle", json!({"x": 8, "y": 8, "width": 12, "height": 12})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null})).unwrap();
    app.three_d.page = "object".into();
    app.run(command, entry.params.clone()).unwrap();
    let classic = controls(&mut app, &ctx);
    named(&classic, "Add as Single Graphic");
    assert!(!classic.iter().any(|node| node.label() == Some("Roughness")));

    app.ui.screen_mode = 3;
    assert!(!crate::menus::menu_entries(&app).into_iter().any(|entry| entry.command.as_deref() == Some(command) && entry.enabled));
    assert!(app.run(command, entry.params).is_err());
}

#[test]
fn the_materials_tab_lists_the_graphics_and_maps_one_in_one_undo_step() {
    let (mut app, ctx) = materials_app();
    ctx.enable_accesskit();
    let nodes = controls(&mut app, &ctx);
    named(&nodes, "Add as Single Graphic");
    named(&nodes, "Graphic");
    let history = undo_len(&app);
    super::run_action(&mut app, crate::dialogs::three_d_materials::Action::Map("Graphic".into()));
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(1));
    assert_eq!(graphics(&app)[0]["symbol"], "Graphic");
    assert_eq!(undo_len(&app), history + 1);
    // The mapped graphic is listed with its settings, and Remove Graphic takes it off.
    let nodes = controls(&mut app, &ctx);
    named(&nodes, "Remove Graphic");
    named(&nodes, "Scale");
    // Inflate keeps the graphic and lists it with its face and settings.
    set_type(&mut app, "inflate").unwrap();
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(1));
    let nodes = controls(&mut app, &ctx);
    named(&nodes, "Remove Graphic");
    named(&nodes, "Scale");
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui));
    out.textures_delta.clear();
    let text = crate::tests_labels::shapes_text(&out);
    assert!(text.contains("Face") && !text.contains("Graphics map onto"), "{text}");
}

#[test]
fn on_revolve_the_materials_tab_maps_onto_the_side_without_a_face_choice() {
    let (mut app, ctx) = materials_app();
    ctx.enable_accesskit();
    super::run_action(&mut app, crate::dialogs::three_d_materials::Action::Map("Graphic".into()));
    let drawn = |app: &mut VectorcraftApp| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(app, ui));
        out.textures_delta.clear();
        crate::tests_labels::shapes_text(&out)
    };
    assert!(drawn(&mut app).contains("Face"));
    // Revolve keeps the graphic on its side and lists it without Face; a pick maps another.
    set_type(&mut app, "revolve").unwrap();
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(1));
    let history = undo_len(&app);
    super::run_action(&mut app, crate::dialogs::three_d_materials::Action::Map("Graphic".into()));
    assert_eq!(graphics(&app).as_array().map(Vec::len), Some(2));
    assert_eq!(undo_len(&app), history + 1);
    named(&controls(&mut app, &ctx), "Scale");
    let text = drawn(&mut app);
    assert!(text.contains("Mapped graphics") && !text.contains("Face"), "{text}");
}

#[test]
fn art_can_be_added_as_a_graphic_before_any_3d_effect() {
    let mut app = app();
    let history = undo_len(&app);
    super::run_action(&mut app, crate::dialogs::three_d_materials::Action::Add(None));
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(app.session.active().unwrap().doc.symbols.len(), 1);
    // The selection is still the square, not an instance.
    let id = app.session.active().unwrap().selection.objects[0];
    assert!(matches!(app.session.active().unwrap().doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::Path { .. }));
    assert!(painted_text(&mut app, show).contains("Add as Single Graphic"));
}

fn symbols(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.symbols.iter().map(|symbol| symbol.name.clone()).collect()
}

/// Answers Yes to the open delete question.
fn answer_yes(panel: &mut crate::tests::panel_harness::Panel) {
    let ctx = panel.ctx().clone();
    {
        let mut app = panel.app();
        let host = app.dialogs().expect("a window");
        let id = host.with(|h| h.open_dialogs()).last().expect("a delete question").id;
        host.with(|h| {
            h.set_json_field(&ctx, id, "choice", json!(craft::ui::dialog::PromptChoice::Proceed)).unwrap();
            h.confirm_by_id(&ctx, id)
        });
        crate::dialogs::host::pump(&mut app, &ctx);
    }
    panel.frame();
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
fn a_right_click_deletes_a_graphic_without_mapping_it() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    let mapped = graphics(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, show);
    panel.room(egui::vec2(400.0, 2400.0));
    panel.frame();
    let history = undo_len(&panel.app());
    panel.secondary_click("Graphic");
    panel.click_menu_item("Delete Graphic");
    answer_yes(&mut panel);
    assert_eq!(symbols(&panel.app()), Vec::<String>::new());
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert_eq!(graphics(&panel.app()), mapped, "the object keeps its place for the graphic");
    assert!(panel.enabled("Remove Graphic"));
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(symbols(&panel.app()), ["Graphic"]);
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

#[test]
fn a_graphics_handle_drags_it_over_its_face_in_one_undo_step() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    let (app, mut fixture) = handles_fixture(app);
    let history = undo_len(&app.borrow());
    // Straight on, the graphic's handle is at the center of the square.
    let handle = screen_at(150.0, 150.0);
    let target = screen_at(170.0, 140.0);
    // A press away from the handle is left to the tool.
    let away = screen_at(110.0, 110.0);
    assert!(!grabs(&app, &mut fixture, away));
    let before = graphics(&app.borrow());
    fixture.drag_hold_at(handle, target - handle);
    assert_eq!(undo_len(&app.borrow()), history, "previewed while the pointer is down");
    assert_ne!(graphics(&app.borrow()), before, "the preview moved the graphic");
    fixture.release_at(target);
    assert_eq!(undo_len(&app.borrow()), history + 1);
    let g = graphics(&app.borrow())[0].clone();
    assert!((g["x"].as_f64().unwrap() - 20.0).abs() < 0.11 && (g["y"].as_f64().unwrap() + 10.0).abs() < 0.11, "{g}");
    // With another selected object whose graphics differ, the artboard shows no handles.
    let square = app.borrow().session.active().unwrap().selection.objects[0].0;
    let other = {
        let mut app = app.borrow_mut();
        let other = app.run("shape.rectangle", json!({"x": 400, "y": 400, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
        app.run("select.set", json!({"ids": [square, other]})).unwrap();
        other
    };
    fixture.idle(1);
    assert!(!grabs(&app, &mut fixture, target));
    app.borrow_mut().run("select.set", json!({"ids": [square]})).unwrap();
    fixture.idle(1);
    assert!(grabs(&app, &mut fixture, target), "the selected object's graphic has its handle");
    // With the tab closed, the artboard shows no handles.
    app.borrow_mut().three_d.page = "rotation".into();
    fixture.idle(1);
    assert!(!grabs(&app, &mut fixture, target));
    app.borrow_mut().three_d.page = "materials".into();
    fixture.idle(1);
    // With its 3D effect hidden and a visible one after it, the hidden effect's graphics show no handles.
    {
        let mut app = app.borrow_mut();
        let st = app.session.active_mut().unwrap();
        let id = st.selection.objects[0];
        let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
        n.appearance.effects[0].visible = false;
        n.appearance.effects.push(vectorcraft_effects::new_effect("threeD.extrude", &json!({})).unwrap());
        // An edit moves the revision, as a command's does.
        st.revision += 1;
    }
    fixture.idle(1);
    assert!(!grabs(&app, &mut fixture, target));
    assert_ne!(other, square);
}

/// The graphics' handles are placed on a frame built once for each revision of the document, and not at all for an
/// object without graphics.
#[test]
fn the_graphics_frame_is_built_once_for_each_revision() {
    let (app, _) = materials_app();
    let (app, mut fixture) = handles_fixture(app);
    let cached = |app: &Rc<RefCell<VectorcraftApp>>| app.borrow().three_d.frames.as_ref().map(|(_, frame)| std::sync::Arc::clone(frame));
    fixture.idle(1);
    assert!(cached(&app).is_none_or(|frame| frame.is_none()), "no graphics, no frame");
    app.borrow_mut().run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    fixture.idle(1);
    let first = cached(&app).unwrap();
    assert!(first.is_some());
    fixture.idle(1);
    assert!(std::sync::Arc::ptr_eq(&first, &cached(&app).unwrap()), "the same revision reuses the frame");
    app.borrow_mut().run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    fixture.idle(1);
    assert!(!std::sync::Arc::ptr_eq(&first, &cached(&app).unwrap()), "an edit builds it again");
}

/// `app` with the graphics' handles over an 800 × 600 canvas, and the handle the trial reads the app through.
fn handles_fixture(mut app: VectorcraftApp) -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
    show_panel(&mut app);
    let app = Rc::new(RefCell::new(app));
    let drawn = Rc::clone(&app);
    // The handles are canvas controls: they show in the body of a canvas over the app's view, as the document's canvas
    // shows them.
    let mut fixture = Fixture::new(move |ui| {
        let mut app = drawn.borrow_mut();
        let room = ui.max_rect();
        let view = canvas_space(&app, room).view;
        craft::ui::canvas::Canvas::new("Document").view(view).show_at(ui, room, |ui, body| {
            if let Some(space) = craft::ui::canvas::canvas_space(&body.env) {
                SHOWN_SPACE.with(|shown| shown.set(Some(space)));
                handles::show(&mut app, ui, &space);
            }
        });
    });
    fixture.room(egui::vec2(800.0, 600.0)).settle();
    (app, fixture)
}

/// Shows the 3D and Materials panel: the graphics' handles show while it shows its Materials tab.
fn show_panel(app: &mut VectorcraftApp) {
    if !crate::panel_docking::visible(app, super::ID) {
        app.run("window.panel", json!({ "panel": super::ID })).unwrap();
    }
}

/// The canvas's mapping between document points and the screen over `rect`.
fn canvas_space(app: &VectorcraftApp, rect: egui::Rect) -> CanvasSpace {
    let view = app.view().cloned().unwrap_or_default();
    CanvasSpace::new(view.canvas(app.ui_scaling(), rect), 1.0)
}

thread_local! {
    /// The space of the canvas [`handles_fixture`] last showed, as its body reads it.
    static SHOWN_SPACE: std::cell::Cell<Option<CanvasSpace>> = const { std::cell::Cell::new(None) };
}

/// Where document point (`x`, `y`) is on the canvas of [`handles_fixture`], as the canvas shows it.
fn screen_at(x: f64, y: f64) -> egui::Pos2 {
    let space = SHOWN_SPACE.with(std::cell::Cell::get).expect("the canvas has shown");
    space.view.to_screen(craft_geom::Point::new(x, y))
}

/// Whether a drag from `from` moves a graphic (it records an undo step then); a drag that did is undone.
fn grabs(app: &Rc<RefCell<VectorcraftApp>>, fixture: &mut Fixture, from: egui::Pos2) -> bool {
    let history = undo_len(&app.borrow());
    fixture.drag_at(from, egui::vec2(12.0, 0.0));
    let moved = undo_len(&app.borrow()) > history;
    if moved {
        app.borrow_mut().run("edit.undo", json!({})).unwrap();
        fixture.idle(1);
    }
    moved
}

/// A held drag of a graphic's handle previews the move without drafting rendered 3D effects, and its release records
/// one undo step.
#[test]
fn a_graphic_handle_drag_does_not_draft_rendered_3d() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    let (app, mut fixture) = handles_fixture(app);
    let history = undo_len(&app.borrow());
    let (from, by) = (screen_at(150.0, 150.0), egui::vec2(12.0, 0.0));
    fixture.drag_hold_at(from, by).settle();
    assert!(app.borrow().session.in_interaction(), "the held drag previews the move");
    assert!(!drafting(&app.borrow()), "a handle drag draws at the quality each effect holds");
    fixture.release_at(from + by).settle();
    assert!(!app.borrow().session.in_interaction());
    assert_eq!(undo_len(&app.borrow()), history + 1, "the release records one undo step");
}

#[test]
fn a_geometry_effect_after_the_3d_effect_hides_the_graphics_handles() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    let (app, mut fixture) = handles_fixture(app);
    let handle = screen_at(150.0, 150.0);
    let push_effect = |object: usize, id: &str, params: Value| {
        let mut guard = app.borrow_mut();
        let st = guard.session.active_mut().unwrap();
        let object = st.selection.objects[object];
        let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(object).unwrap();
        n.appearance.effects.truncate(1);
        n.appearance.effects.push(vectorcraft_effects::new_effect(id, &params).unwrap());
    };
    // A Transform effect after the 3D effect draws the graphic 40 pt to the right of the frame's
    // place for it: the artboard shows no handle there.
    push_effect(0, "distort.transform", json!({"moveH": 40.0}));
    fixture.idle(1);
    assert!(!grabs(&app, &mut fixture, handle));
    // A Drop Shadow after it leaves the graphic where the frame places it: the handle shows.
    push_effect(0, "stylize.dropShadow", json!({}));
    fixture.idle(1);
    assert!(grabs(&app, &mut fixture, handle));
    // A second selected object with the same graphic and a Transform effect after its 3D effect:
    // a drag would move its graphic too, so the artboard shows no handles.
    {
        let mut app = app.borrow_mut();
        let square = app.session.active().unwrap().selection.objects[0].0;
        let other = app.run("shape.rectangle", json!({"x": 400, "y": 400, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}}))
            .unwrap();
        app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
        app.run("select.set", json!({"ids": [square, other]})).unwrap();
    }
    fixture.idle(1);
    assert!(grabs(&app, &mut fixture, handle));
    push_effect(1, "distort.transform", json!({"moveH": 40.0}));
    fixture.idle(1);
    assert!(!grabs(&app, &mut fixture, handle));
}

#[test]
fn a_hidden_fill_shows_no_handles_for_its_graphics() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    show_panel(&mut app);
    // The 3D effect, with its graphic, moves onto the square's fill.
    let fill = {
        let st = app.session.active_mut().unwrap();
        let id = st.selection.objects[0];
        let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
        let fx = n.appearance.effects.remove(0);
        let fill = n.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        n.appearance.effects_mut(Some(fill)).unwrap().push(fx);
        fill
    };
    let shown = |app: &mut VectorcraftApp| handles::graphic_handles(app).is_some_and(|(_, _, handles)| !handles.is_empty());
    assert!(shown(&mut app), "the visible fill's graphic has a handle");
    {
        let st = app.session.active_mut().unwrap();
        let id = st.selection.objects[0];
        let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
        if let Some(vectorcraft_doc::AppearanceItem::Fill(f)) = n.appearance.items.get_mut(fill) {
            f.visible = false;
        }
    }
    assert!(!shown(&mut app), "the hidden fill draws no graphic, so it has no handle");
}

#[test]
fn a_click_on_a_graphics_handle_records_no_undo_step() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic", "x": 5.03})).unwrap();
    let (app, mut fixture) = handles_fixture(app);
    let history = undo_len(&app.borrow());
    let handle = screen_at(155.03, 150.0);
    fixture.click_at(handle);
    assert_eq!(undo_len(&app.borrow()), history);
    assert_eq!(graphics(&app.borrow())[0]["x"], json!(5.03));
}

#[test]
fn a_selection_change_during_a_handle_drag_ends_it() {
    let (mut app, _) = materials_app();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    let square = app.session.active().unwrap().selection.objects[0].0;
    // A second object with the same graphic.
    let other = app.run("shape.rectangle", json!({"x": 400, "y": 400, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}}))
        .unwrap();
    app.run("threeD.mapGraphic", json!({"symbol": "Graphic"})).unwrap();
    app.run("select.set", json!({"ids": [square]})).unwrap();
    let graphic_of = |app: &VectorcraftApp, id: u64| {
        let n = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        n.appearance.effects[0].params["graphics"][0].clone()
    };
    let before = graphic_of(&app, other);
    let (app, mut fixture) = handles_fixture(app);
    let (handle, target, further) = (screen_at(150.0, 150.0), screen_at(170.0, 140.0), screen_at(190.0, 130.0));
    fixture.drag_hold_at(handle, target - handle);
    // The selection changes to the other object while the pointer is down: the drag ends there.
    app.borrow_mut().run("select.set", json!({"ids": [other]})).unwrap();
    fixture.idle(1);
    fixture.release_at(further);
    assert_eq!(graphic_of(&app.borrow(), other), before, "the other object's graphic moved");
    let moved = graphic_of(&app.borrow(), square);
    assert!((moved["x"].as_f64().unwrap() - 20.0).abs() < 0.11, "{moved}");
}

/// Quick Actions › Expand as Wireframes shows for every object type, and turns the selected 3D
/// object into a group of stroked edges in one undo step.
#[test]
fn expand_as_wireframes_replaces_the_object_with_its_edges() {
    for kind in ["extrude", "inflate", "revolve", "plane"] {
        let mut app = app();
        set_type(&mut app, kind).unwrap();
        let text = painted_text(&mut app, show);
        assert!(text.contains("Quick Actions") && text.contains("Expand as Wireframes"), "{kind}: {text}");
        let id = app.session.active().unwrap().selection.objects[0];
        let history = undo_len(&app);
        super::expand_as_wireframes(&mut app).unwrap();
        assert_eq!(undo_len(&app), history + 1, "{kind}");
        let st = app.session.active().unwrap();
        assert!(matches!(st.doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::Group { .. }), "{kind}");
        assert_eq!(st.selection.objects, vec![id], "{kind}");
        // The group has no 3D effect: the panel offers the object types again.
        assert!(target(&app).is_none(), "{kind}");
    }
    // Without a 3D effect in the selection, nothing changes.
    let mut app = app();
    let history = undo_len(&app);
    assert!(super::expand_as_wireframes(&mut app).is_err());
    assert_eq!(undo_len(&app), history);
}

/// With General › Expand as Wireframes Traces Strokes as Single Lines on, the panel's button gives a
/// stroked plane as one path.
#[test]
fn expand_as_wireframes_follows_the_single_lines_preference() {
    for on in [false, true] {
        let mut app = app();
        app.run("paint.setStroke", json!({"color": "#000000"})).unwrap();
        app.run("prefs.set", json!({"key": "wireframesTraceStrokesAsLines", "value": on})).unwrap();
        set_type(&mut app, "plane").unwrap();
        let id = app.session.active().unwrap().selection.objects[0];
        super::expand_as_wireframes(&mut app).unwrap();
        let paths = app.session.active().unwrap().doc.node(id).unwrap().children().unwrap().len();
        assert_eq!(paths == 1, on, "{on}: {paths} paths");
    }
}

/// An app with a square given Extrude & Bevel with `params`, and the panel on its Lighting page.
fn lighting(params: Value) -> (Rc<RefCell<VectorcraftApp>>, Fixture) {
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": params})).unwrap();
    app.three_d.page = "lighting".into();
    let (app, mut fixture) = shown(app);
    // As tall as a docked panel: the button below the sphere sits past a 300-point room's bottom.
    fixture.room(egui::vec2(400.0, crate::tests::panel_harness::ROOM.y)).settle();
    (app, fixture)
}

/// The panel on its page `page` with the app's dialogs over it, for a test that answers the Color Picker.
fn with_dialogs(mut app: VectorcraftApp, page: &str) -> crate::tests::panel_harness::Panel {
    app.three_d.page = page.into();
    let mut panel = crate::tests::panel_harness::Panel::showing(app, |app, ui| {
        show(app, ui);
        crate::tests::picks::dialogs(app, ui);
    });
    panel.room(egui::vec2(1000.0, 1600.0));
    panel
}

/// Presses the color well `name`, which opens the Color Picker, and returns the picker.
fn press_well(panel: &mut crate::tests::panel_harness::Panel, name: &str) -> craft::ui::dialog::DialogId {
    panel.click_role(name, craft::ui::contract::Role::COLOR_WELL);
    panel.frame();
    let app = panel.app();
    app.color_dialogs.pickers.last().map(|open| open.id).unwrap_or_else(|| panic!("{name} opened no Color Picker"))
}

/// Closes `picker` with OK on `color`, or with Cancel after `color` was entered when `keep` is false.
fn close_picker(panel: &mut crate::tests::panel_harness::Panel, picker: craft::ui::dialog::DialogId, color: &str, keep: bool) {
    let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
    dialogs.with(|h| h.set_json_field(&ctx, picker, "color", json!(color))).unwrap();
    panel.frame();
    assert!(dialogs.with(|h| if keep { h.confirm_by_id(&ctx, picker) } else { h.cancel_by_id(&ctx, picker) }));
    panel.frame();
    panel.frame();
    assert!(panel.app().color_dialogs.pickers.is_empty(), "the picker closed");
}

/// Setting `key` of the first selected effect and the number of undo steps.
fn setting(panel: &crate::tests::panel_harness::Panel, key: &str) -> (Value, usize) {
    let app = panel.app();
    (effect(&app).1[key].clone(), undo_len(&app))
}

/// Checks that `picker` refuses an OK with `reason`: `ui.dialog.confirm` says it and leaves the picker open, and the OK
/// button closes it with the reason in the status bar and no undo step.
fn refuses(panel: &mut crate::tests::panel_harness::Panel, picker: craft::ui::dialog::DialogId, reason: &str) {
    let history = undo_len(&panel.app());
    let dialogs = panel.app().dialogs().unwrap();
    let params = json!({"dialog": picker.value().to_string()});
    let refused = dialogs.with(|h| crate::dialogs::color_picker::check_confirm(&panel.app(), h, &params));
    assert_eq!(refused, Err(reason.to_owned()));
    close_picker(panel, picker, "#00ff00", true);
    let app = panel.app();
    assert_eq!((app.ui.status.as_str(), undo_len(&app)), (reason, history));
}

const EFFECT_CHANGED: &str = "The 3D effect changed while the Color Picker was open. Open it again to continue.";

/// The light's Color Picker records one undo step for a changed color. Cancel and OK on the opening color record none.
/// OK refuses a changed effect, including a same-type replacement that differs only in depth.
#[test]
fn the_lights_color_swatch_sets_the_single_lights_color_in_one_undo_step() {
    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightColor": "#112233", "depth": 40.0}})).unwrap();
    let mut panel = with_dialogs(app, "lighting");
    let history = undo_len(&panel.app());
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#ff8040", false);
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#112233", true);
    assert_eq!(setting(&panel, "lightColor"), (json!("#112233"), history));
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#ff8040", true);
    assert_eq!(setting(&panel, "lightColor"), (json!("#ff8040"), history + 1));
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#ff8040"));

    let picker = press_well(&mut panel, "Color");
    panel.app().run("effect.remove", json!({"index": 0, "item": null})).unwrap();
    panel.app().run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lightColor": "#ff8040", "depth": 80.0}})).unwrap();
    refuses(&mut panel, picker, EFFECT_CHANGED);
    assert_eq!(setting(&panel, "lightColor").0, json!("#ff8040"));
    assert_eq!(setting(&panel, "depth").0.as_f64(), Some(80.0));

    let picker = press_well(&mut panel, "Color");
    panel.app().run("effect.setParams", json!({"index": 0, "item": null, "threeDType": "revolve"})).unwrap();
    refuses(&mut panel, picker, EFFECT_CHANGED);
    assert_eq!(setting(&panel, "lightColor").0, json!("#ff8040"), "the effect that replaced the first keeps its color");

    let picker = press_well(&mut panel, "Color");
    panel.app().run("effect.setParams", json!({"index": 0, "item": null, "params": {"lightColor": "#abcdef"}})).unwrap();
    refuses(&mut panel, picker, EFFECT_CHANGED);
    assert_eq!(setting(&panel, "lightColor").0, json!("#abcdef"), "a color set under the open picker stays");
}

/// In a list of lights the picker colors the light selected when it opened and leaves the others. A list that changed
/// under the open picker, or one that replaced the single light, takes no answer. A light with no color of its own
/// shows and opens on white, whatever the single light's color is. An oversized list falls back to the single light.
#[test]
fn the_lights_color_swatch_sets_the_selected_light_of_a_list() {
    let mut app = app();
    let two = json!([{"color": "#112233", "rotation": 20.0}, {"color": "#445566", "rotation": -35.0}]);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": two}})).unwrap();
    app.three_d.light = 1;
    let mut panel = with_dialogs(app, "lighting");
    let history = undo_len(&panel.app());
    let picker = press_well(&mut panel, "Color");
    assert!(panel.shows_role("Color", craft::ui::contract::Role::DIALOG));
    close_picker(&mut panel, picker, "#ff8040", true);
    let want = json!([{"color": "#112233", "rotation": 20.0}, {"color": "#ff8040", "rotation": -35.0}]);
    assert_eq!(setting(&panel, "lights"), (want, history + 1));

    let plain = json!({"lightColor": "#ff8040", "lights": [{"color": "#112233"}, {"rotation": 20.0}]});
    panel.app().run("effect.setParams", json!({"index": 0, "item": null, "params": plain})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#ffffff"));
    let before = setting(&panel, "lights");
    let picker = press_well(&mut panel, "Color");
    let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
    assert!(dialogs.with(|h| h.confirm_by_id(&ctx, picker)));
    panel.frame();
    panel.frame();
    assert_eq!(setting(&panel, "lights"), before, "OK on the color the picker opened with changes nothing");

    for before in [json!([{"color": "#00ff00"}, {"color": "#0000ff"}]), Value::Null] {
        let set = |panel: &crate::tests::panel_harness::Panel, lights: &Value| {
            panel.app().run("effect.setParams", json!({"index": 0, "item": null, "params": {"lights": lights}})).unwrap();
        };
        set(&panel, &before);
        panel.frame();
        let picker = press_well(&mut panel, "Color");
        let other = json!([{"color": "#abcdef"}]);
        set(&panel, &other);
        refuses(&mut panel, picker, EFFECT_CHANGED);
        assert_eq!(setting(&panel, "lights").0, other, "{before}");
    }

    {
        let mut app = panel.app();
        let st = app.session.active_mut().unwrap();
        let id = st.selection.objects[0];
        let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
        node.appearance.effects[0].params["lights"] = Value::Array(vec![json!({"color": "#112233"}); vectorcraft_three_d::MAX_LIGHTS + 1]);
    }
    panel.frame();
    let picker = press_well(&mut panel, "Color");
    assert_eq!(panel.app().color_dialogs.pickers.last().unwrap().start.to_hex(), "#ff8040");
    close_picker(&mut panel, picker, "#ff8040", false);
}

/// Objects whose lists of lights differ only in colors all take the picked color in the selected light, as one undo step,
/// and keep their other lights. The swatch shows as mixed for the light they disagree on and not for the one they share.
/// An object whose lights differ in another setting keeps its list.
#[test]
fn the_lights_color_picker_reaches_lists_that_differ_only_in_colors() {
    let mut app = app();
    let lights = |first: &str, second: &str, rotation: f64| json!([{"color": first}, {"color": second, "rotation": rotation}]);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": lights("#112233", "#ff0000", 20.0)}})).unwrap();
    let mut ids = vec![app.session.active().unwrap().selection.objects[0].0];
    for (first, second, rotation) in [("#112233", "#0000ff", 20.0), ("#112233", "#445566", 70.0)] {
        let id = app.run("shape.rectangle", json!({"x": 250, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": lights(first, second, rotation)}})).unwrap();
        ids.push(id);
    }
    app.run("select.set", json!({"ids": ids})).unwrap();
    let mut panel = with_dialogs(app, "lighting");
    let well = |panel: &crate::tests::panel_harness::Panel| panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL);
    assert_eq!(well(&panel).as_deref(), Some("#112233"), "the light the objects share");
    panel.app().three_d.light = 1;
    panel.frame();
    assert_eq!(well(&panel).as_deref(), Some("Mixed"));

    let history = undo_len(&panel.app());
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#00ff00", true);
    let stored = |panel: &crate::tests::panel_harness::Panel, id: u64| {
        let app = panel.app();
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["lights"].clone()
    };
    let picked = lights("#112233", "#00ff00", 20.0);
    assert_eq!([ids[0], ids[1]].map(|id| stored(&panel, id)), [picked.clone(), picked]);
    assert_eq!(stored(&panel, ids[2]), lights("#112233", "#445566", 70.0));
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert_eq!(well(&panel).as_deref(), Some("#00ff00"), "the object the pick leaves out does not show as mixed");
}

/// Lists that write the same settings in another form (`20` and `20.0`, a default left out or written) all take the
/// picked color. A list whose other light holds a value that is not a color is left out, so it does not stop the pick
/// for the rest.
#[test]
fn the_lights_color_picker_matches_lists_by_value_and_leaves_out_unreadable_ones() {
    let mut app = app();
    let lists = [
        json!([{"color": "#112233"}, {"color": "#ff0000", "rotation": 20}]),
        json!([{"color": "#445566", "softness": 0}, {"color": "#0000ff", "rotation": 20.0}]),
        json!([{"color": 42}, {"color": "#0000ff", "rotation": 20}]),
        json!([{"color": "ff0000 "}, {"color": "#0000ff", "rotation": 20}]),
    ];
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    let mut ids = vec![app.session.active().unwrap().selection.objects[0].0];
    for _ in 1..lists.len() {
        ids.push(app.run("shape.rectangle", json!({"x": 250, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap());
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    }
    let st = app.session.active_mut().unwrap();
    for (id, lights) in ids.iter().zip(&lists) {
        let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(vectorcraft_doc::NodeId(*id)).unwrap();
        node.appearance.effects[0].params["lights"] = lights.clone();
    }
    app.run("select.set", json!({"ids": ids})).unwrap();
    app.three_d.light = 1;
    let mut panel = with_dialogs(app, "lighting");
    let picker = press_well(&mut panel, "Color");
    close_picker(&mut panel, picker, "#00ff00", true);
    let app = panel.app();
    let color = |id: u64| {
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        node.appearance.effects[0].params["lights"][1]["color"].clone()
    };
    let colors: Vec<Value> = ids.iter().map(|id| color(*id)).collect();
    assert_eq!(json!(colors), json!(["#00ff00", "#00ff00", "#0000ff", "#0000ff"]));
}

/// A saved light whose color is not a color shows and opens on white, and OK replaces the stored value, also with white.
/// Both confirmation paths refuse a saved light entry that is not an object and preserve the entry.
#[test]
fn the_lights_color_picker_replaces_a_stored_value_that_is_not_a_color() {
    for stored in [json!(42), json!("ff0000 ")] {
        let mut app = app();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"lights": [{"color": "#112233"}]}})).unwrap();
        let st = app.session.active_mut().unwrap();
        let id = st.selection.objects[0];
        let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
        node.appearance.effects[0].params["lights"] = json!([{"color": stored}]);
        let mut panel = with_dialogs(app, "lighting");
        assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#ffffff"), "{stored}");
        let history = undo_len(&panel.app());
        let picker = press_well(&mut panel, "Color");
        assert_eq!(panel.app().color_dialogs.pickers.last().unwrap().start.to_hex(), "#ffffff", "{stored}");
        let (dialogs, ctx) = (panel.app().dialogs().unwrap(), panel.ctx().clone());
        assert!(dialogs.with(|h| h.confirm_by_id(&ctx, picker)));
        panel.frame();
        panel.frame();
        assert_eq!(setting(&panel, "lights"), (json!([{"color": "#ffffff"}]), history + 1), "{stored}");
    }

    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    let st = app.session.active_mut().unwrap();
    let id = st.selection.objects[0];
    let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
    node.appearance.effects[0].params["lights"] = json!([false]);
    let mut panel = with_dialogs(app, "lighting");
    let picker = press_well(&mut panel, "Color");
    refuses(&mut panel, picker, "This light can't take a color.");
    assert_eq!(setting(&panel, "lights").0, json!([false]));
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

/// The custom shading color of a classic effect opens the picker in the panel too, and an OK after another document
/// came to the front changes neither document.
#[test]
fn the_custom_shading_color_swatch_opens_the_color_picker() {
    let mut app = app();
    let params = json!({"surface": "plastic", "shadingColor": "custom", "shadingCustom": "#336699"});
    app.run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null, "params": params})).unwrap();
    let st = app.session.active_mut().unwrap();
    let id = st.selection.objects[0];
    let node = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap();
    node.appearance.effects[0].params["shadingCustom"] = json!("ff0000 ");
    let mut panel = with_dialogs(app, "lighting");
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#000000"));
    let picker = press_well(&mut panel, "Color");
    assert_eq!(panel.app().color_dialogs.pickers.last().unwrap().start.to_hex(), "#000000");
    close_picker(&mut panel, picker, "#ff8040", true);
    assert_eq!(effect(&panel.app()).1["shadingCustom"], json!("#ff8040"));

    let picker = press_well(&mut panel, "Color");
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    refuses(&mut panel, picker, "The active document changed while the Color Picker was open");
    panel.app().run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(effect(&panel.app()).1["shadingCustom"], json!("#ff8040"));

    let other = panel.app().run("shape.rectangle", json!({"x": 250, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
    let params = json!({"surface": "plastic", "shadingColor": "custom", "shadingCustom": "#FF8040"});
    panel.app().run("effect.apply", json!({"effect": "threeD.classicExtrude", "item": null, "params": params})).unwrap();
    panel.app().run("select.set", json!({"ids": [id.0, other]})).unwrap();
    panel.frame();
    assert_eq!(panel.value_role("Color", craft::ui::contract::Role::COLOR_WELL).as_deref(), Some("#ff8040"));

    let modern = panel.app().run("shape.rectangle", json!({"x": 50, "y": 250, "width": 80, "height": 80})).unwrap()["id"].as_u64().unwrap();
    panel.app().run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"depth": 40.0}})).unwrap();
    panel.app().run("select.set", json!({"ids": [id.0, modern]})).unwrap();
    panel.frame();
    let picker = press_well(&mut panel, "Color");
    panel.app().run("effect.setParams", json!({"ids": [modern], "index": 0, "item": null, "params": {"depth": 80.0}})).unwrap();
    let history = undo_len(&panel.app());
    close_picker(&mut panel, picker, "#00ff00", true);
    assert_eq!(setting(&panel, "shadingCustom"), (json!("#00ff00"), history + 1));
}

/// A material's Base Color swatch sets the material's color in one undo step and keeps its opacity. An OK after the
/// material was replaced by another of its name, or deleted, changes nothing.
#[test]
fn a_materials_base_color_swatch_opens_the_color_picker() {
    let mut app = app();
    let surface = json!({"roughness": 0.5, "metallic": 0.2, "baseColor": [1.0, 1.0, 1.0, 0.5]});
    app.run("material.new", json!({"name": "Paint", "surface": surface})).unwrap();
    super::material_library::select_imported(&mut app, "Paint");
    let mut panel = with_dialogs(app, "materials");
    let base = |panel: &crate::tests::panel_harness::Panel| panel.app().session.doc().unwrap().doc.material("Paint").unwrap().surface.base_color;
    let history = undo_len(&panel.app());
    let picker = press_well(&mut panel, "Base Color");
    close_picker(&mut panel, picker, "#ffffff", true);
    assert_eq!(undo_len(&panel.app()), history, "the color it already has records no undo step");
    let picker = press_well(&mut panel, "Base Color");
    close_picker(&mut panel, picker, "#ff0000", true);
    assert_eq!((base(&panel), undo_len(&panel.app())), (Some([1.0, 0.0, 0.0, 0.5]), history + 1));

    let changed = "The material changed while the Color Picker was open. Open it again to continue.";
    let picker = press_well(&mut panel, "Base Color");
    panel.app().run("material.delete", json!({"name": "Paint"})).unwrap();
    panel.app().run("material.new", json!({"name": "Paint", "surface": {"roughness": 0.9, "metallic": 0.0}})).unwrap();
    refuses(&mut panel, picker, changed);
    assert_eq!(base(&panel), None, "the new material keeps the artwork's color");
    let picker = press_well(&mut panel, "Base Color");
    panel.app().run("material.delete", json!({"name": "Paint"})).unwrap();
    refuses(&mut panel, picker, changed);
}

/// The lighting widget's part for light `n` (from 1): its screen-reader name and the control to press.
fn light(fixture: &Fixture, n: usize) -> (String, craft::ui::testing::Target) {
    let tree = fixture.tree();
    let prefix = format!("Light {n}:");
    let key = tree
        .keys()
        .into_iter()
        .find(|key| tree.name_of(*key).is_some_and(|name| name.starts_with(&prefix)))
        .unwrap_or_else(|| panic!("no lighting widget part for light {n}"));
    (tree.name_of(key).unwrap_or_default().to_string(), fixture.target(key).unwrap())
}

fn merged_light(app: &VectorcraftApp) -> (f64, f64) {
    let (id, params) = effect(app);
    let merged = vectorcraft_effects::merged_params(&id, &params);
    (merged["lightRotation"].as_f64().unwrap(), merged["lightHeight"].as_f64().unwrap())
}

/// A key press of `key`, for a frame that carries several.
fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
}

/// Dragging a light in the lighting widget previews its new Rotation and Height while the pointer
/// is down and records one undo step when it is released; a press without a drag changes nothing.
#[test]
fn the_lighting_widget_drags_a_light_in_one_undo_step() {
    let (app, mut fixture) = lighting(json!({}));
    let (name, at) = light(&fixture, 1);
    assert_eq!(name, "Light 1: Rotation 125.3°, Height 30.0°");
    let start = merged_light(&app.borrow());
    let history = undo_len(&app.borrow());
    let by = egui::vec2(30.0, 20.0);
    fixture.drag_hold_at(at.center(), by);
    assert_ne!(merged_light(&app.borrow()), start, "the light follows the pointer while it is down");
    assert_eq!(undo_len(&app.borrow()), history, "nothing is recorded while the pointer is down");
    fixture.release_at(at.center() + by);
    assert_eq!(undo_len(&app.borrow()), history + 1);
    assert_ne!(merged_light(&app.borrow()), start);
    app.borrow_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(merged_light(&app.borrow()), start);
    // A press that does not move the light changes nothing.
    fixture.idle(1);
    let (_, at) = light(&fixture, 1);
    fixture.click(&at);
    assert_eq!(merged_light(&app.borrow()), start);
    assert_eq!(undo_len(&app.borrow()), history, "the undone step stays undone");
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
    app.three_d.page = "lighting".into();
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

/// A press on a light selects it in the list without an undo step, and the button beside Add Light and Delete Light
/// moves only the selected light to the back of the object, then back to the front.
#[test]
fn the_lighting_widget_selects_a_light_and_moves_it_behind_the_object() {
    let spec = |rotation: f64| json!({"color": "#ffffff", "intensity": 80.0, "rotation": rotation, "height": 30.0, "softness": 0.0, "behind": false});
    let (app, mut fixture) = lighting(json!({"lights": [spec(0.0), spec(180.0)]}));
    let history = undo_len(&app.borrow());
    let (_, second) = light(&fixture, 2);
    fixture.click(&second);
    assert_eq!(undo_len(&app.borrow()), history, "a press on a light changes nothing");
    let to_back = fixture.by_label("Move Light to Back").unwrap();
    fixture.click(&to_back);
    assert_eq!(undo_len(&app.borrow()), history + 1);
    let behind = || effect(&app.borrow()).1["lights"].as_array().unwrap().iter().map(|l| l["behind"].clone()).collect::<Vec<_>>();
    assert_eq!(behind(), [json!(false), json!(true)]);
    let (name, _) = light(&fixture, 2);
    assert_eq!(name, "Light 2: Rotation 180.0°, Height 30.0°, Light behind the object");
    let to_front = fixture.by_label("Move Light to Front").unwrap();
    fixture.click(&to_front);
    assert_eq!(behind(), [json!(false), json!(false)]);
    assert_eq!(undo_len(&app.borrow()), history + 2);
}

/// The reset dot beside a light's Intensity sets the default the effect draws with, for the single light and for the
/// selected light of a list, each click one undo step.
#[test]
fn the_intensity_reset_dot_sets_the_default_the_effect_draws_with() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    app.run("effect.apply", json!({"effect": "threeD.revolve", "item": null, "params": {"lightIntensity": 35.0}})).unwrap();
    app.three_d.page = "lighting".into();
    let mut panel = Panel::new(app, show);
    let reset = |panel: &mut Panel| {
        let shapes = panel.clipped_shapes();
        let dot = panel.part_rect_role("Intensity", Role::LABEL, craft::behavior::PartKey::new("reset")).expect("the Intensity reset dot");
        let filled = |shape: &egui::Shape| matches!(shape, egui::Shape::Circle(mark) if dot.contains(mark.center) && mark.fill.a() > 0);
        assert!(shapes.iter().any(|(_, shape)| filled(shape)), "the reset dot is painted filled");
        panel.click_at(dot.center());
    };
    let merged = |panel: &Panel| {
        let (id, params) = effect(&panel.app());
        vectorcraft_effects::merged_params(&id, &params)
    };
    let history = undo_len(&panel.app());
    reset(&mut panel);
    let default = vectorcraft_effects::default_params("threeD.revolve").unwrap()["lightIntensity"].as_f64();
    assert_eq!(merged(&panel)["lightIntensity"].as_f64(), default, "the single light's default");
    assert!(merged(&panel)["lights"].is_null());
    assert_eq!(undo_len(&panel.app()), history + 1);

    panel.type_into("Intensity", "35");
    panel.click("Add Light");
    panel.type_into("Intensity", "45");
    let before = merged(&panel)["lights"].clone();
    assert_eq!(before.as_array().map(Vec::len), Some(2));
    assert_eq!(before[0]["intensity"].as_f64(), Some(35.0));
    assert_eq!(before[1]["intensity"].as_f64(), Some(45.0), "the added light is selected");
    let history = undo_len(&panel.app());
    reset(&mut panel);
    let after = merged(&panel)["lights"].clone();
    let default = vectorcraft_three_d::Light::default().intensity * 100.0;
    assert_eq!(after[1]["intensity"].as_f64(), Some(default), "the default of a light in a list");
    assert_eq!(after[0], before[0], "the other light stays as it is");
    assert_eq!(undo_len(&panel.app()), history + 1);
}

/// The reset dots beside a light's Rotation and Height set the default the effect draws with, each click one undo step,
/// and are clear once they have.
#[test]
fn the_rotation_and_height_reset_dots_set_the_defaults_the_effect_draws_with() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let mut app = app();
    let params = json!({"lightRotation": 20.0, "lightHeight": 55.0});
    app.run("effect.apply", json!({"effect": "threeD.revolve", "item": null, "params": params})).unwrap();
    app.three_d.page = "lighting".into();
    let mut panel = Panel::new(app, show);
    // As tall as a docked panel, so the rows below the sphere are in it.
    panel.room(crate::tests::panel_harness::ROOM);
    panel.frame();
    let defaults = vectorcraft_effects::default_params("threeD.revolve").unwrap();
    for (name, key) in [("Rotation", "lightRotation"), ("Height", "lightHeight")] {
        // A label has the reset part only while its value differs from the default.
        let dot = |panel: &Panel| panel.part_rect_role(name, Role::LABEL, craft::behavior::PartKey::new("reset"));
        let at = dot(&panel).unwrap_or_else(|| panic!("the {name} reset dot")).center();
        let history = undo_len(&panel.app());
        panel.click_at(at);
        let (id, params) = effect(&panel.app());
        assert_eq!(vectorcraft_effects::merged_params(&id, &params)[key].as_f64(), defaults[key].as_f64(), "{name}");
        assert_eq!(undo_len(&panel.app()), history + 1, "{name}: one undo step");
        panel.frame();
        assert!(dot(&panel).is_none(), "{name} is at its default");
    }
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
        app.three_d.page = "lighting".into();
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
    app.three_d.page = "object".into();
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

/// A light the pointer took has the keyboard focus: the arrow keys raise and lower it and turn it
/// around the object, 1° a press or 15° with Shift, changing only the setting each press moves, one
/// undo step a frame, and a press at a limit records nothing.
#[test]
fn the_arrow_keys_move_the_focused_light() {
    let (app, mut fixture) = lighting(json!({"lightRotation": 10.04, "lightHeight": 89.5}));
    let (_, at) = light(&fixture, 1);
    fixture.click(&at);
    let history = undo_len(&app.borrow());
    fixture.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(merged_light(&app.borrow()), (10.04, 90.0), "Up leaves the Rotation as it is");
    assert_eq!(undo_len(&app.borrow()), history + 1);
    fixture.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
    assert_eq!(merged_light(&app.borrow()), (10.04, 90.0));
    assert_eq!(undo_len(&app.borrow()), history + 1, "Height stays at 90° and nothing is recorded");
    // Down then Up in one frame, in that order: back at 90°.
    fixture.frame(vec![key_press(egui::Key::ArrowDown, egui::Modifiers::NONE), key_press(egui::Key::ArrowUp, egui::Modifiers::NONE)]).idle(1);
    assert_eq!(merged_light(&app.borrow()), (10.04, 90.0));
    assert_eq!(undo_len(&app.borrow()), history + 1);
    // Presses that arrive in one frame all move the light, as one undo step.
    let presses = vec![
        key_press(egui::Key::ArrowLeft, egui::Modifiers::SHIFT),
        key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
        key_press(egui::Key::ArrowDown, egui::Modifiers::NONE),
    ];
    fixture.frame(presses).idle(1);
    assert_eq!(merged_light(&app.borrow()), (25.0, 88.0));
    assert_eq!(undo_len(&app.borrow()), history + 2);
}

fn assets(app: &mut VectorcraftApp) -> Vec<Value> {
    app.run("assets.list", json!({})).unwrap()["assets"].as_array().unwrap().clone()
}

/// The panel always shows Export 3D Object; it adds only the selected objects that have a 3D
/// effect to Asset Export as 3D assets, in one undo step, selects their assets there and shows the
/// Asset Export panel. Run again, it records nothing and still selects them.
#[test]
fn export_3d_object_adds_the_selected_3d_objects_to_asset_export() {
    let mut app = app();
    assert!(painted_text(&mut app, show).contains("Export 3D Object"));
    // Without a 3D object: the button is dimmed, and an error, nothing recorded, no asset.
    let history = undo_len(&app);
    assert!(!super::can_export_3d(&app));
    assert!(super::export_3d_object(&mut app).is_err());
    assert_eq!((undo_len(&app), assets(&mut app).len()), (history, 0));
    let a = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    assert!(painted_text(&mut app, show).contains("Export 3D Object"));
    let plain = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    // A hidden 3D effect draws nothing to export: the object is left out like one without.
    let hidden = app.run("shape.rectangle", json!({"x": 100, "y": 250, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("effect.setParams", json!({"index": 0, "item": null, "visible": false})).unwrap();
    assert!(!super::can_export_3d(&app));
    assert!(super::export_3d_object(&mut app).is_err());
    app.run("select.set", json!({"ids": [plain, a, hidden]})).unwrap();
    assert!(super::can_export_3d(&app));
    assert!(!crate::panel_docking::visible(&app, crate::panels::asset_export::ID));
    let history = undo_len(&app);
    super::export_3d_object(&mut app).unwrap();
    assert_eq!(undo_len(&app), history + 1);
    let list = assets(&mut app);
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!((list[0]["name"].clone(), list[0]["format3D"].clone()), (json!("Box"), json!("usda")));
    let asset = list[0]["id"].as_u64().unwrap();
    assert_eq!(crate::panels::asset_export::selected(&app), [asset]);
    assert!(crate::panel_docking::visible(&app, crate::panels::asset_export::ID));
    // Already an asset: no undo step, the same asset selected again, the panel left showing.
    crate::panels::asset_export::doc_panel(&mut app).unwrap().selection = Default::default();
    super::export_3d_object(&mut app).unwrap();
    assert_eq!((undo_len(&app), assets(&mut app).len()), (history + 1, 1));
    assert_eq!(crate::panels::asset_export::selected(&app), [asset]);
    assert!(crate::panel_docking::visible(&app, crate::panels::asset_export::ID));
    // Undo takes the asset away.
    app.run("edit.undo", json!({})).unwrap();
    assert!(assets(&mut app).is_empty());
}

/// A selected 3D object inside another selected 3D object is not collected on its own: the outer
/// object's asset holds it.
#[test]
fn export_3d_object_leaves_out_a_3d_object_inside_another() {
    let mut app = app();
    let inner = app.session.active().unwrap().selection.objects[0].0;
    set_type(&mut app, "extrude").unwrap();
    let other = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [inner, other]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [inner, group]})).unwrap();
    let selected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    assert!(selected.contains(&inner) && selected.contains(&group), "{selected:?}");
    super::export_3d_object(&mut app).unwrap();
    let list = assets(&mut app);
    assert_eq!(list.iter().map(|a| a["nodes"].clone()).collect::<Vec<_>>(), [json!([group])]);
}

/// A 3D effect on a group's fill draws nothing to export: the button is dimmed for that group
/// alone, and beside a 3D object the group is left out instead of refusing them both.
#[test]
fn export_3d_object_leaves_out_a_group_with_a_3d_fill() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let other = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [other]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude"})).unwrap();
    // `effect.apply` puts a group's 3D effect on the group itself; a file can hold one on its fill.
    app.session
        .edit("fill", |d, _| {
            let n = d.node_mut(vectorcraft_doc::NodeId(group)).unwrap();
            let fx = n.appearance.effects.remove(0);
            n.appearance.items[0].effects_mut().push(fx);
            Ok(())
        })
        .unwrap();
    assert!(
        vectorcraft_effects::has_solid(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(group)).unwrap()),
        "the fill holds the effect"
    );
    assert!(!super::can_export_3d(&app));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    app.run("select.set", json!({"ids": [a, group]})).unwrap();
    assert!(super::can_export_3d(&app));
    super::export_3d_object(&mut app).unwrap();
    let list = assets(&mut app);
    assert_eq!(list.iter().map(|a| a["nodes"].clone()).collect::<Vec<_>>(), [json!([a])]);
}

/// Whether Export 3D Object is available as the panel reads it ([`super::can_export_3d_shown`]),
/// checked against the state worked out from scratch ([`super::can_export_3d`]); with a document
/// open, the panel keeps it for the document's uid and revision.
fn exportable(app: &mut VectorcraftApp, why: &str) -> bool {
    let fresh = super::can_export_3d(app);
    assert_eq!(super::can_export_3d_shown(app), fresh, "{why}");
    if let Some(key) = app.session.active().map(|st| (st.uid, st.revision)) {
        assert_eq!(app.canvas.three_d_exportable, Some((key, fresh)), "{why}");
    }
    fresh
}

/// The Export 3D Object state the panel keeps for a revision equals the state worked out from
/// scratch: with no document and no selection, for plain paths, with a 3D object selected first or
/// last, for a path of a compound path whose compound path has the effect, after the effect is
/// hidden, Undo and Redo, in another document and back, and for a group whose 3D effect moves onto
/// its fill.
#[test]
fn export_3d_object_state_kept_for_a_revision_equals_a_fresh_one() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    assert!(!exportable(&mut app, "no document"));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert!(!exportable(&mut app, "no selection"));
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (p, q) = (rect(&mut app, 10.0), rect(&mut app, 40.0));
    app.run("select.set", json!({"ids": [p, q]})).unwrap();
    assert!(!exportable(&mut app, "plain paths"));
    let solid = rect(&mut app, 70.0);
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    app.run("select.set", json!({"ids": [solid, p, q]})).unwrap();
    assert!(exportable(&mut app, "a 3D object first"));
    app.run("select.set", json!({"ids": [p, q]})).unwrap();
    assert!(!exportable(&mut app, "plain paths again"));
    app.run("select.set", json!({"ids": [p, q, solid]})).unwrap();
    assert!(exportable(&mut app, "a 3D object last"));
    let (a, b) = (rect(&mut app, 100.0), rect(&mut app, 110.0));
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    let compound = app.session.active().unwrap().selection.objects[0].0;
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null})).unwrap();
    let member = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(compound)).unwrap().children().unwrap()[0].id.0;
    app.run("select.set", json!({"ids": [p, q]})).unwrap();
    assert!(!exportable(&mut app, "plain paths before the compound path's member"));
    app.run("select.set", json!({"ids": [p, member]})).unwrap();
    assert!(exportable(&mut app, "a path of a 3D compound path"));
    // An edit that leaves the selection as it is.
    app.run("effect.setParams", json!({"ids": [compound], "index": 0, "item": null, "visible": false})).unwrap();
    assert!(!exportable(&mut app, "the compound path's 3D effect hidden"));
    app.run("edit.undo", json!({})).unwrap();
    assert!(exportable(&mut app, "Undo"));
    app.run("edit.redo", json!({})).unwrap();
    assert!(!exportable(&mut app, "Redo"));
    app.run("edit.undo", json!({})).unwrap();
    assert!(exportable(&mut app, "Undo again"));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    assert!(!exportable(&mut app, "a new document"));
    app.session.set_active(0);
    assert!(exportable(&mut app, "back to the first document"));
    // A group's own 3D effect exports; the same effect on its fill does not.
    app.run("select.set", json!({"ids": [p, q]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [group]})).unwrap();
    app.run("appearance.addFill", json!({})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude"})).unwrap();
    assert!(exportable(&mut app, "a group with its own 3D effect"));
    app.session
        .edit("fill", |d, _| {
            let n = d.node_mut(vectorcraft_doc::NodeId(group)).unwrap();
            let fx = n.appearance.effects.remove(0);
            n.appearance.items[0].effects_mut().push(fx);
            Ok(())
        })
        .unwrap();
    assert!(!exportable(&mut app, "a group with a 3D effect on its fill"));
}

/// A frame of the panel works out the Export 3D Object state once and keeps it for the document's
/// revision: later frames read it, and a new revision works it out again.
#[test]
fn export_3d_object_state_is_worked_out_once_per_revision() {
    let key = |app: &VectorcraftApp| app.session.active().map(|st| (st.uid, st.revision)).unwrap();
    let mut app = app();
    painted_text(&mut app, show);
    assert_eq!(app.canvas.three_d_exportable, Some((key(&app), false)));
    // A wrong answer planted for this revision is what the panel reads: nothing works it out again.
    app.canvas.three_d_exportable = Some((key(&app), true));
    assert!(super::can_export_3d_shown(&mut app));
    painted_text(&mut app, show);
    assert_eq!(app.canvas.three_d_exportable, Some((key(&app), true)));
    app.run("select.none", json!({})).unwrap();
    painted_text(&mut app, show);
    assert_eq!(app.canvas.three_d_exportable, Some((key(&app), false)));
}

/// The Materials tab's Properties show Roughness and Metallic, and a change of them is one undo
/// step that writes the effect's `material`.
#[test]
fn the_materials_tab_sets_roughness_and_metallic_in_one_undo_step() {
    let (mut app, ctx) = materials_app();
    ctx.enable_accesskit();
    let nodes = controls(&mut app, &ctx);
    named(&nodes, "Roughness");
    named(&nodes, "Metallic");
    let history = undo_len(&app);
    let before = begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("material", json!({"roughness": 0.3, "metallic": 0.6}))]);
    commit(&mut app, GESTURE, before);
    assert_eq!(undo_len(&app), history + 1);
    assert_eq!(effect(&app).1["material"], json!({"roughness": 0.3, "metallic": 0.6}));
}

/// A drag that goes back to the value it began with previews that value again, and its release leaves the effect
/// as it was without an undo step.
#[test]
fn a_drag_back_to_its_start_value_restores_it() {
    let (mut app, _) = materials_app();
    let history = undo_len(&app);
    let start = effect(&app).1;
    let before = begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("material", json!({"roughness": 1.0, "metallic": 0.5}))]);
    assert_eq!(effect(&app).1["material"]["metallic"], 0.5);
    update(&mut app, GESTURE, &[("material", json!({"roughness": 1.0, "metallic": 0.0}))]);
    assert_eq!(effect(&app).1["material"]["metallic"].as_f64().unwrap_or(0.0), 0.0, "the preview follows the slider back");
    commit(&mut app, GESTURE, before);
    assert_eq!(effect(&app).1, start);
    assert_eq!(undo_len(&app), history);
    assert!(!app.session.in_interaction());
}

/// A Metallic slider dragged away and back on an effect whose `material` leaves Metallic out keeps the effect as it
/// was and records no undo step.
#[test]
fn a_metallic_drag_back_to_its_start_keeps_a_partial_material() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (mut app, _) = materials_app();
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"material": {"roughness": 0.3}}})).unwrap();
    let mut panel = Panel::new(app, show);
    let start = effect(&panel.app()).1;
    let history = undo_len(&panel.app());
    let slider = panel.rect_role("Metallic", Role::SLIDER);
    panel.drag_hold_role("Metallic", Role::SLIDER, egui::vec2(10.0, 0.0));
    panel.frame_with(vec![egui::Event::PointerMoved(slider.center() + egui::vec2(30.0, 0.0))]);
    assert!(effect(&panel.app()).1["material"]["metallic"].as_f64().unwrap() > 0.0);
    // Past the slider's left end, Metallic is back at 0.
    panel.frame_with(vec![egui::Event::PointerMoved(slider.left_center() - egui::vec2(20.0, 0.0))]);
    assert_eq!(effect(&panel.app()).1, start, "the held drag shows the effect as it began");
    panel.release();
    assert_eq!(effect(&panel.app()).1, start);
    assert_eq!(undo_len(&panel.app()), history);
}

fn selected_materials(app: &VectorcraftApp) -> Vec<Value> {
    let st = app.session.active().unwrap();
    st.selection
        .objects
        .iter()
        .map(|id| {
            let t = super::find(st.doc.node(*id).unwrap()).unwrap();
            let material = vectorcraft_effects::merged_params(&t.effect, &t.params)["material"].clone();
            json!({"roughness": material.get("roughness").and_then(Value::as_f64).unwrap_or(1.0),
                "metallic": material.get("metallic").and_then(Value::as_f64).unwrap_or(0.0)})
        })
        .collect()
}

/// A Roughness and a Metallic the selected objects hold with different values are shown blank with their reset dots
/// filled; a typed Roughness sets it on every object and keeps each object's Metallic.
#[test]
fn a_mixed_material_shows_its_defaults_and_sets_every_object() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (mut app, _) = materials_app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    app.run("effect.setParams", json!({"index": 0, "item": null, "params": {"material": {"roughness": 0.5}}})).unwrap();
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"material": {"roughness": 0.2, "metallic": 1.0}}})).unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.three_d.page = "materials".into();
    let mut panel = Panel::new(app, show);
    for name in ["Roughness", "Metallic"] {
        assert!(panel.shows_role(name, Role::SLIDER));
        assert_eq!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some(""), "a mixed {name} is shown blank");
        assert!(panel.part_rect_role(name, Role::LABEL, craft::behavior::PartKey::new("reset")).is_some(), "{name} has a filled reset dot");
    }
    let history = undo_len(&panel.app());
    let (fields, _) = mixed_settings(&panel.app());
    assert!(fields.is_mixed("__materialRoughness"));
    assert!(fields.is_mixed("__materialMetallic"));
    panel.type_into("Roughness", "0.4");
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert_eq!(selected_materials(&panel.app()), vec![json!({"roughness": 0.4, "metallic": 0.0}), json!({"roughness": 0.4, "metallic": 1.0})]);
    let (fields, _) = mixed_settings(&panel.app());
    assert!(!fields.is_mixed("__materialRoughness"));
    assert!(fields.is_mixed("__materialMetallic"));
    assert_eq!(panel.value_role("Roughness", Role::SPIN_BUTTON).unwrap().parse::<f64>().unwrap(), 0.4);
}

/// Numeric entry commits once, unchanged entry does nothing, a slider drag commits on release,
/// and the reset dot applies to every selected effect in one step.
#[test]
fn the_materials_sliders_commit_typing_dragging_and_resetting() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let (app, _) = materials_app();
    let mut panel = Panel::new(app, show);
    let history = undo_len(&panel.app());
    let journal = panel.app().session.journal.len();
    panel.type_into("Roughness", "0.3");
    assert_eq!(undo_len(&panel.app()), history + 1);
    assert_eq!(effect(&panel.app()).1["material"], json!({"roughness": 0.3, "metallic": 0.0}));
    {
        let app = panel.app();
        let commands = app.session.journal.since(journal);
        assert_eq!(commands.len(), 1, "typing commits one command");
        assert_eq!(commands[0].0, "effect.setParams");
    }
    let params = effect(&panel.app()).1;
    panel.type_into("Roughness", "0.3");
    assert_eq!(undo_len(&panel.app()), history + 1, "typing the same value adds no undo step");
    assert_eq!(effect(&panel.app()).1, params);

    let from = panel.rect_role("Metallic", Role::SLIDER).center();
    panel.drag_hold_role("Metallic", Role::SLIDER, egui::vec2(10.0, 0.0));
    for dx in [15.0, 20.0, 25.0] {
        panel.frame_with(vec![egui::Event::PointerMoved(from + egui::vec2(dx, 0.0))]);
        assert!(panel.app().session.in_interaction());
        assert_eq!(undo_len(&panel.app()), history + 1, "a held drag adds no undo step");
    }
    let preview = effect(&panel.app()).1;
    assert!(preview["material"]["metallic"].as_f64().unwrap() > 0.0);
    panel.release();
    assert_eq!(undo_len(&panel.app()), history + 2, "release records the whole drag once");
    assert_eq!(effect(&panel.app()).1, preview);
    assert!(!panel.app().session.in_interaction());

    {
        let mut app = panel.app();
        let a = app.session.active().unwrap().selection.objects[0].0;
        let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.inflate", "item": null, "params": {"material": {"roughness": 0.2, "metallic": 1.0}}}))
            .unwrap();
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
    }
    panel.frame();
    let before = selected_materials(&panel.app());
    let history = undo_len(&panel.app());
    let reset = panel.part_rect_role("Roughness", Role::LABEL, craft::behavior::PartKey::new("reset")).unwrap();
    panel.click_at(reset.center());
    assert_eq!(undo_len(&panel.app()), history + 1, "reset is one step for the selection");
    let after = selected_materials(&panel.app());
    for (before, after) in before.iter().zip(after) {
        assert_eq!(after["roughness"], 1.0);
        assert_eq!(after["metallic"], before["metallic"]);
    }
}

#[test]
fn rendered_warning_reaches_the_status_bar() {
    let mut app = app();
    let a = app.session.active().unwrap().selection.objects[0].0;
    let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [
            {"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}
        ]}}),
    )
    .unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    set_type(&mut app, "extrude").unwrap();
    super::set_render(&mut app, "rendered", None);
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
    app.ui.status.clear();
    super::set_render(&mut app, "rendered", Some("low"));
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
}

#[test]
fn live_rendered_edits_report_fallback_for_single_and_batched_targets() {
    for count in [1, 2] {
        let mut app = app();
        let a = app.session.active().unwrap().selection.objects[0].0;
        let mut ids = vec![a];
        if count == 2 {
            let b = app.run("shape.rectangle", json!({"x": 250, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            ids.push(b);
        }
        app.run("select.set", json!({"ids": ids})).unwrap();
        app.run(
            "paint.setFill",
            json!({"gradient": {"kind": "linear", "stops": [
                {"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}
            ]}}),
        )
        .unwrap();
        set_type(&mut app, "extrude").unwrap();
        super::set_render(&mut app, "rendered", Some("low"));
        for phase in [Live::Dragging, Live::Released] {
            app.ui.status.clear();
            send(&mut app, Map::from_iter([("depth".into(), json!(40))]), phase);
            assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY, "{count} targets");
        }
    }
}

/// A live edit whose preview has no warning clears the warning an earlier preview showed, and
/// leaves a status line that something else set in between.
#[test]
fn a_live_edit_without_a_warning_clears_the_earlier_one() {
    let gradient = json!({"gradient": {"kind": "linear", "stops": [
        {"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}
    ]}});
    let mut app = app();
    app.run("paint.setFill", gradient.clone()).unwrap();
    set_type(&mut app, "extrude").unwrap();
    super::set_render(&mut app, "rendered", Some("low"));
    send(&mut app, Map::from_iter([("depth".into(), json!(40))]), Live::Released);
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    send(&mut app, Map::from_iter([("depth".into(), json!(50))]), Live::Released);
    assert_eq!(app.ui.status, "");

    app.run("paint.setFill", gradient.clone()).unwrap();
    send(&mut app, Map::from_iter([("depth".into(), json!(60))]), Live::Released);
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
    app.status("Something else");
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    send(&mut app, Map::from_iter([("depth".into(), json!(70))]), Live::Released);
    assert_eq!(app.ui.status, "Something else");

    // A newer status line with the same text is kept too.
    app.run("paint.setFill", gradient.clone()).unwrap();
    send(&mut app, Map::from_iter([("depth".into(), json!(80))]), Live::Released);
    app.status(vectorcraft_effects::rendered::OPAQUE_ONLY);
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    send(&mut app, Map::from_iter([("depth".into(), json!(90))]), Live::Released);
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
}

/// A drag whose preview falls back to shaded faces and is then canceled, or dragged back to where it
/// began, clears the fallback warning, since the restored settings render; a newer status line stays.
#[test]
fn a_canceled_drag_clears_the_fallback_warning_its_preview_showed() {
    let fresh = || {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 500, "height": 500})).unwrap();
        let render = json!({"mode": "rendered", "quality": "low", "resolution": 300});
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"depth": 50, "render": render}})).unwrap();
        app.ui.status.clear();
        app
    };
    let too_large = vectorcraft_effects::rendered::TOO_LARGE;
    for back in [false, true] {
        let mut app = fresh();
        let before = begin(&mut app, GESTURE);
        update(&mut app, GESTURE, &[("depth", json!(2000.0))]);
        assert_eq!(app.ui.status, too_large);
        if back {
            update(&mut app, GESTURE, &[("depth", json!(50.0))]);
        } else {
            pass(&mut app, &before, EditEvent::cancel(GESTURE, CancelReason::Escape, None));
        }
        assert_eq!(effect(&app).1["depth"], 50.0);
        assert_eq!(app.ui.status, "", "dragged back: {back}");
    }
    let mut app = fresh();
    let before = begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(2000.0))]);
    app.status("Something else");
    pass(&mut app, &before, EditEvent::cancel(GESTURE, CancelReason::Escape, None));
    assert_eq!(app.ui.status, "Something else");

    // A warning an earlier edit of other objects showed stays when a drag that showed none is canceled.
    let mut app = fresh();
    let square = app.session.active().unwrap().selection.objects[0].0;
    let a = app.run("shape.rectangle", json!({"x": 600, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 750, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run(
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [
            {"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}
        ]}}),
    )
    .unwrap();
    set_type(&mut app, "extrude").unwrap();
    super::set_render(&mut app, "rendered", Some("low"));
    app.ui.status.clear();
    send(&mut app, Map::from_iter([("depth".into(), json!(40))]), Live::Released);
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
    app.run("select.set", json!({"ids": [square]})).unwrap();
    let before = begin(&mut app, GESTURE);
    update(&mut app, GESTURE, &[("depth", json!(60.0))]);
    pass(&mut app, &before, EditEvent::cancel(GESTURE, CancelReason::Escape, None));
    assert_eq!(app.ui.status, vectorcraft_effects::rendered::OPAQUE_ONLY);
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

/// Raster Settings OK keeps a rendered warning that a selected object outside the dialog still
/// gives after the objects the dialog opened on render again.
#[test]
fn raster_settings_keeps_the_warning_of_another_selected_object() {
    use craft::ui::dialog::dialog_id;

    use crate::tests::panel_harness::Panel;

    let mut app = app();
    let render = json!({"render": {"mode": "rendered", "quality": "low", "resolution": 2400}});
    let mut big = || {
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 3000, "height": 3000})).unwrap()["id"].as_u64().unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": render})).unwrap();
        id
    };
    let (p, q) = (big(), big());
    // An object with a gradient fill, selected first, gives another warning.
    let o = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let gradient = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]});
    app.run("paint.setFill", json!({"gradient": gradient})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"render": {"mode": "rendered", "quality": "low"}}})).unwrap();
    app.run("select.set", json!({"ids": [o]})).unwrap();
    assert_eq!(super::rendered_warning_of(&app, &[o]).as_deref(), Some(vectorcraft_effects::rendered::OPAQUE_ONLY));
    app.run("select.set", json!({"ids": [q]})).unwrap();
    app.ui.status = vectorcraft_effects::rendered::TOO_LARGE.to_owned();
    let mut panel = Panel::new(app, show_with_dialogs);
    panel.frame();
    panel.click("Render Settings");
    panel.click("Raster Settings…");
    panel.frame();
    let (dialog, ctx) = (dialog_id(super::raster::KIND), panel.ctx().clone());
    panel.app().run("select.set", json!({"ids": [o, p, q]})).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog, "resolution", json!(1))).unwrap();
    panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
    panel.frame();
    panel.frame();
    assert_eq!(render_of(&panel.app(), q)["resolution"].as_f64(), Some(1.0));
    assert_eq!(render_of(&panel.app(), p)["resolution"].as_f64(), Some(2400.0));
    assert_eq!(panel.app().ui.status, vectorcraft_effects::rendered::TOO_LARGE, "the other selected object still falls back");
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

/// The panel with the window's dialogs run and their held answers applied, as in the app's frame.
fn show_with_dialogs(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    app.ui_ctx = Some(ui.ctx().clone());
    show(app, ui);
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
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

/// Object `id`'s 3D effect's render settings.
fn render_of(app: &VectorcraftApp, id: u64) -> Value {
    app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].params["render"].clone()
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
