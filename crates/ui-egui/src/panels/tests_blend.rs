//! The Blend panel drawn headless: its controls do nothing until the selection allows them. Make
//! needs two or more objects, Spacing and Orientation need a blend or two or more objects, and the
//! other buttons need a blend. Make blends the selection, Create Spine sets whether new blends get a
//! spine, and Spacing, Orientation, Type, Ramp, Shift, Fill to Stroke as Rings and Blend Stroke Edges
//! edit the selected blend through `object.blend.options`.

use serde_json::{Value, json};
use vectorcraft_doc::live::{BlendOrientation, BlendSpacing};
use vectorcraft_doc::{BlendSpec, NodeId, NodeKind};
use vectorcraft_engine::Session;

use super::blend::show;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// A document with two 20 pt squares 200 pt apart, both selected.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app
}

/// [`app`] with the squares blended at Smooth Color; the blend is selected.
fn blended() -> (VectorcraftApp, NodeId) {
    let mut app = app();
    let id = app.run("object.blend.make", json!({"smooth": true})).unwrap()["id"].as_u64().unwrap();
    (app, NodeId(id))
}

/// [`app`] with an Align to Path blend, which has a spine for Type and Ramp.
fn pathed() -> (VectorcraftApp, NodeId) {
    let mut app = app();
    let id = app.run("object.blend.make", json!({"smooth": true, "orientation": "path"})).unwrap()["id"].as_u64().unwrap();
    (app, NodeId(id))
}

/// Blends `a` (with a spine, Align to Path) and `b` (with `b_params`), both selected.
fn two_blends(b_params: Value) -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = app();
    let a = NodeId(app.run("object.blend.make", json!({"smooth": true, "orientation": "path"})).unwrap()["id"].as_u64().unwrap());
    let ids: Vec<Value> =
        [0, 200].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let b = NodeId(app.run("object.blend.make", b_params).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    (app, a, b)
}

fn spec(app: &VectorcraftApp, id: NodeId) -> BlendSpec {
    match &app.session.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Blend { spec, .. } => (**spec).clone(),
        k => panic!("not a blend: {k:?}"),
    }
}

fn undo_depth(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The top-level objects of the first layer.
fn top(app: &VectorcraftApp) -> Vec<(NodeId, bool)> {
    let doc = &app.session.active().unwrap().doc;
    doc.layers[0].children().unwrap().iter().map(|n| (n.id, matches!(n.kind, NodeKind::Blend { .. }))).collect()
}

fn info(p: &Panel) -> Value {
    p.app().session.execute("object.blend.info", &json!({})).unwrap()
}

#[test]
fn the_edit_target_is_reused_until_the_document_or_selection_changes() {
    use std::sync::Arc;
    use vectorcraft_doc::SymbolPart;

    use super::blend::edit_target;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = egui::Context::default();
    let art = |app: &mut VectorcraftApp| {
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let ids: Vec<NodeId> = (0..3)
            .map(|i| {
                let value = app.run("shape.rectangle", json!({"x": i * 80, "y": 0, "width": 20, "height": 20})).unwrap();
                NodeId(value["id"].as_u64().unwrap())
            })
            .collect();
        app.run("select.set", json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
        let blend = NodeId(app.run("object.blend.make", json!({"spacing": "steps", "steps": 5})).unwrap()["id"].as_u64().unwrap());
        app.run("select.set", json!({"ids": [ids[0].0, blend.0, ids[1].0]})).unwrap();
        (ids, blend)
    };
    let resolved = |app: &VectorcraftApp| edit_target(app, &ctx).unwrap().1;
    let (ids, blend) = art(&mut app);
    let first = resolved(&app);
    assert_eq!(*first, vec![(ids[0], Some(blend)), (blend, Some(blend)), (ids[1], Some(blend))]);
    for _ in 0..3 {
        assert!(Arc::ptr_eq(&first, &resolved(&app)), "unchanged passes reuse the resolved key");
    }

    // Release, Undo and Redo change the nearest blends while the selected ids stay the same.
    let selection = app.session.active().unwrap().selection.objects.clone();
    let mut previous = first.clone();
    for (cmd, has_blend) in [("object.blend.release", false), ("edit.undo", true), ("edit.redo", false), ("edit.undo", true)] {
        app.run(cmd, json!({})).unwrap();
        // Release selects its results; keep the original ids to isolate the document change.
        app.session.active_mut().unwrap().selection.objects = selection.clone();
        let next = resolved(&app);
        assert_ne!(previous, next, "{cmd} changes the nearest blends for the same selected ids");
        if has_blend {
            assert_eq!(next, first, "Undo restores the nearest blends");
        } else {
            assert_eq!(*next, vec![(ids[0], None), (blend, None), (ids[1], None)], "Release leaves no nearest blends");
        }
        assert!(Arc::ptr_eq(&next, &resolved(&app)), "the new revision reuses its resolution");
        previous = next;
    }

    // Only the middle selected id changes, at the same revision, length, first and last id.
    app.session.active_mut().unwrap().selection.objects[1] = ids[2];
    let changed_selection = resolved(&app);
    assert_ne!(previous, changed_selection, "a selection change updates the resolved pairs");
    assert_eq!(changed_selection[1], (ids[2], None), "the unblended rectangle has no nearest blend");
    assert!(Arc::ptr_eq(&changed_selection, &resolved(&app)), "the new selection reuses its resolution");

    // Symbol parts resolve to no blends, including when the selected object ids stay the same.
    app.session.active_mut().unwrap().selection.symbol_part = Some(SymbolPart { instance: blend, path: vec![0] });
    let part = resolved(&app);
    assert_ne!(changed_selection, part);
    assert_eq!(
        *part,
        vec![(ids[0], None), (ids[2], None), (ids[1], None)],
        "symbol-part selections keep every selected id and resolve none to a blend"
    );
    assert!(Arc::ptr_eq(&part, &resolved(&app)), "the same symbol part reuses its resolution");
    app.session.active_mut().unwrap().selection.symbol_part.as_mut().unwrap().path = vec![1];
    let other_part = resolved(&app);
    assert!(!Arc::ptr_eq(&part, &other_part), "the key is resolved for the new symbol-part selection");
    app.session.active_mut().unwrap().selection.symbol_part = None;
    let whole = resolved(&app);
    assert_ne!(other_part, whole, "leaving symbol-part selection restores the nearest blends");
    assert_eq!(whole, changed_selection);

    // The revert count invalidates the cache even at the same revision and selection.
    app.session.active_mut().unwrap().reverts += 1;
    let reverted = resolved(&app);
    assert!(!Arc::ptr_eq(&whole, &reverted), "the key is resolved for the new document state after reverting");
    assert!(Arc::ptr_eq(&reverted, &resolved(&app)));

    // Another document uses the same ids, revision, revert, history restore and rollback counts and selection.
    let st = app.session.active().unwrap();
    let (revision, reverts, restores, rollbacks, selection) =
        (st.revision, st.reverts, st.history_restores, st.rollbacks, st.selection.objects.clone());
    let (other_ids, other_blend) = art(&mut app);
    assert_eq!((other_ids, other_blend), (ids, blend));
    let st = app.session.active_mut().unwrap();
    st.revision = revision;
    st.reverts = reverts;
    st.history_restores = restores;
    st.rollbacks = rollbacks;
    st.selection.objects = selection;
    let other_document = resolved(&app);
    assert!(!Arc::ptr_eq(&reverted, &other_document), "the key is resolved for the new document state in another document");
    assert!(Arc::ptr_eq(&other_document, &resolved(&app)));
    app.run("document.activate", json!({"index": 0})).unwrap();
    let original_document = resolved(&app);
    assert!(!Arc::ptr_eq(&other_document, &original_document), "the key is resolved for the new document state when returning to the first document");
    assert_eq!(original_document, reverted);
    assert!(Arc::ptr_eq(&original_document, &resolved(&app)));
}

#[test]
fn the_controls_are_dimmed_until_a_blend_or_two_objects_are_selected() {
    let mut app = app();
    app.run("select.none", json!({})).unwrap();
    let mut p = Panel::new(app, show);
    p.frame();
    for name in ["Make", "Spacing:", "Reverse Front to Back"] {
        assert!(!p.enabled(name), "{name} with nothing selected");
    }
    p.app().run("select.all", json!({})).unwrap();
    p.frame();
    assert!(p.enabled("Make") && p.enabled("Spacing:"), "two objects");
    assert!(!p.enabled("Reverse Front to Back"), "no blend");
    p.click("Make");
    p.frame();
    assert!(p.enabled("Reverse Front to Back") && p.enabled("Spacing:"), "a blend");
    assert!(!p.enabled("Make"), "one object");
}

#[test]
fn make_blends_the_selected_objects_in_one_undo_step() {
    let app = app();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    p.click("Make");
    let app = p.app();
    let objects = top(&app);
    assert_eq!(objects.len(), 1, "{objects:?}");
    assert!(objects[0].1, "a blend");
    assert_eq!(undo_depth(&app), depth + 1);
}

#[test]
fn spacing_and_orientation_edit_the_selected_blend() {
    let (app, id) = blended();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    p.click("Spacing:");
    p.click("Specified Steps");
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Steps(5));
    assert_eq!(undo_depth(&p.app()), depth + 1, "one undo step");
    p.click("Spacing:");
    p.click("Specified Distance");
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Distance(10.0));
    p.click("Align to Path");
    assert_eq!(spec(&p.app(), id).orientation, BlendOrientation::AlignToPath);
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Distance(10.0), "Orientation keeps the spacing");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(spec(&p.app(), id).orientation, BlendOrientation::AlignToPage);
}

#[test]
fn fill_to_stroke_as_rings_toggles_the_selected_blend_in_one_undo_step() {
    let (app, id) = blended();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    assert!(!spec(&p.app(), id).rings, "off by default");
    p.click("Fill to Stroke as Rings");
    assert!(spec(&p.app(), id).rings);
    assert_eq!(info(&p)["rings"], json!(true));
    assert_eq!(undo_depth(&p.app()), depth + 1, "one undo step");
    p.click("Fill to Stroke as Rings");
    assert!(!spec(&p.app(), id).rings, "a second click turns it off");
}

#[test]
fn blend_stroke_edges_toggles_the_selected_blend_in_one_undo_step() {
    let (app, id) = blended();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    assert!(!spec(&p.app(), id).stroke_edges, "off by default");
    p.click("Blend Stroke Edges");
    assert!(spec(&p.app(), id).stroke_edges && !spec(&p.app(), id).rings);
    assert_eq!(undo_depth(&p.app()), depth + 1, "one undo step");
    p.click("Blend Stroke Edges");
    assert!(!spec(&p.app(), id).stroke_edges, "a second click turns it off");
}

#[test]
fn create_spine_sets_what_new_blends_get_whatever_is_selected() {
    let (app, id) = blended();
    let (before, depth) = (spec(&app, id), undo_depth(&app));
    let mut p = Panel::new(app, show);
    let mode = |p: &Panel| p.app().session.execute("object.blend.createSpine", &json!({})).unwrap()["mode"].clone();
    p.click("Create Spine:");
    p.click("Never");
    assert_eq!(mode(&p), "never");
    assert_eq!(
        {
            let app = p.app();
            (spec(&app, id), undo_depth(&app))
        },
        (before, depth),
        "the selected blend and the undo history stay as they were"
    );
    // Nothing selected: the select still sets the setting.
    p.app().run("select.none", json!({})).unwrap();
    p.click("Create Spine:");
    p.click("Always");
    assert_eq!(mode(&p), "always");
    p.click("Create Spine:");
    p.click("Never");
    // A blend made now has no spine: Reverse Spine and Ramp are dimmed for it.
    p.app().run("edit.undo", json!({})).unwrap();
    p.app().run("select.all", json!({})).unwrap();
    p.click("Make");
    let (g, blend) = top(&p.app())[0];
    assert!(blend && spec(&p.app(), g).no_spine, "{:?}", top(&p.app()));
    p.frame();
    assert!(!p.enabled("Reverse Spine") && !p.enabled("Type:") && !p.enabled("Ramp:"));
}

#[test]
fn panel_easing_type_ramp_and_shift_edit_the_blend_and_undo() {
    // Type and Ramp need a spine: Align to Path gives the blend one.
    let (app, id) = pathed();
    let mut p = Panel::new(app, show);
    p.click("Type:");
    p.click("Ease Out In");
    assert_eq!(spec(&p.app(), id).ease.kind, vectorcraft_doc::BlendEaseType::OutIn);
    for (name, key) in [("Ramp:", "ramp"), ("Shift:", "colorShift")] {
        let (before, depth) = (info(&p)[key].clone(), undo_depth(&p.app()));
        p.type_into(name, "30");
        assert_ne!(info(&p)[key], before, "{key}");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{key} is one undo step");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(info(&p)[key], before);
    }
}

#[test]
fn a_ramp_drag_is_one_undo_step() {
    let (app, id) = pathed();
    let (before, depth) = (spec(&app, id), undo_depth(&app));
    let mut p = Panel::new(app, show);
    // A drag along the slider from its middle to the right, the button held.
    p.drag_hold_role("Ramp:", craft::ui::contract::Role::SLIDER, egui::vec2(60.0, 0.0));
    // While the button is down the blend shows the new value, and no undo step is recorded yet.
    assert!(p.app().session.in_interaction(), "the drag is in progress");
    assert_ne!(spec(&p.app(), id), before, "the drag previews on the blend");
    assert_eq!(undo_depth(&p.app()), depth);
    p.release();
    assert!(!p.app().session.in_interaction(), "the release ends the drag");
    assert!(spec(&p.app(), id).ease.ramp > before.ease.ramp);
    assert_eq!(undo_depth(&p.app()), depth + 1, "the whole drag is one undo step");
    p.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(spec(&p.app(), id), before);
}

/// The blend follows a wheel run over Steps or Distance before the run ends, and the run is one undo step.
#[test]
fn a_wheel_run_on_steps_or_distance_shows_on_the_blend_as_it_turns() {
    for (field, start, turned) in [
        ("Steps:", json!({"spacing": "steps", "steps": 5}), BlendSpacing::Steps(8)),
        ("Distance:", json!({"spacing": "distance", "distance": 10}), BlendSpacing::Distance(13.0)),
    ] {
        let (mut app, id) = blended();
        app.run("object.blend.options", start).unwrap();
        let (before, depth) = (spec(&app, id).spacing, undo_depth(&app));
        let mut p = Panel::new(app, show);
        p.wheel_field(field, 3);
        assert_eq!(spec(&p.app(), id).spacing, turned, "{field} shows before the run ends");
        assert_eq!(undo_depth(&p.app()), depth, "{field}: the run is not over");
        p.end_wheel();
        assert_eq!(spec(&p.app(), id).spacing, turned, "{field} keeps the value");
        assert_eq!(undo_depth(&p.app()), depth + 1, "{field} is one undo step");
        p.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(spec(&p.app(), id).spacing, before, "{field}");
    }
}

/// Typing 0.5 over a Distance that previewed goes on past its "0", which the command refuses: the typing stays in the
/// field, the blend stays at the last distance it showed, and Enter sets 0.5 pt.
#[test]
fn a_distance_under_one_types_over_a_previewed_one() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, id) = blended();
    app.run("object.blend.options", json!({"spacing": "distance", "distance": 10})).unwrap();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    p.click_role("Distance:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("20");
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Distance(20.0));
    let status = p.app().ui.status.clone();
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("0");
    p.frame();
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Distance(20.0), "the blend stays at the last value it showed");
    assert_eq!(p.app().ui.status, status, "no refusal shows while typing");
    p.type_text(".5");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Distance(0.5));
    assert_eq!(undo_depth(&p.app()), depth + 1);
}

/// With no blend selected, Steps sets what new blends start with once its edit ends: Escape leaves the setting alone.
#[test]
fn escape_in_steps_leaves_the_spacing_of_new_blends() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let mut app = app();
    app.run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();
    let spacing = |p: &Panel| p.app().session.prefs.blend_options.unwrap().spacing;
    let mut p = Panel::new(app, show);
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("9");
    p.key(Key::Escape, Modifiers::NONE);
    assert_eq!(spacing(&p), BlendSpacing::Steps(5));
    p.type_into("Steps:", "9");
    assert_eq!(spacing(&p), BlendSpacing::Steps(9));
}

#[test]
fn ramp_and_shift_edit_every_selected_blend_and_keep_their_other_options() {
    let mut app = app();
    let a = NodeId(app.run("object.blend.make", json!({"spacing": "steps", "steps": 3, "orientation": "path"})).unwrap()["id"].as_u64().unwrap());
    let ids: Vec<Value> =
        [0, 200].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let b =
        NodeId(app.run("object.blend.make", json!({"spacing": "distance", "distance": 12, "orientation": "path"})).unwrap()["id"].as_u64().unwrap());
    app.run("object.blend.setEasing", json!({"id": b.0, "easingType": "easeInOut", "colorShift": -40})).unwrap();
    app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    let mut p = Panel::new(app, show);
    for name in ["Ramp:", "Shift:"] {
        let (before_a, before_b, depth) = {
            let app = p.app();
            (spec(&app, a), spec(&app, b), undo_depth(&app))
        };
        p.type_into(name, "75");
        let (after_a, after_b) = {
            let app = p.app();
            (spec(&app, a), spec(&app, b))
        };
        assert_eq!(undo_depth(&p.app()), depth + 1, "one undo step for both blends");
        // The value typed goes to both; each keeps its own spacing, type and the other value.
        if name == "Ramp:" {
            assert!((after_a.ease.ramp - 0.75).abs() < 1e-9 && (after_b.ease.ramp - 0.75).abs() < 1e-9, "{after_a:?} {after_b:?}");
            assert_eq!((after_a.color_shift, after_b.color_shift), (before_a.color_shift, before_b.color_shift));
        } else {
            assert_eq!((after_a.color_shift, after_b.color_shift), (75.0, 75.0), "{after_a:?} {after_b:?}");
            assert_eq!((after_a.ease.ramp, after_b.ease.ramp), (before_a.ease.ramp, before_b.ease.ramp));
        }
        assert_eq!((after_a.spacing, after_b.spacing), (BlendSpacing::Steps(3), BlendSpacing::Distance(12.0)));
        assert_eq!((after_a.ease.kind, after_b.ease.kind), (before_a.ease.kind, before_b.ease.kind));
    }
}

#[test]
fn ramp_is_dimmed_while_a_selected_blend_has_no_spine() {
    // The first selected blend has a spine and the second has none: the engine refuses easing for
    // the pair, so Ramp is dimmed; Shift still edits both.
    let (app, a, b) = two_blends(json!({"smooth": true, "createSpine": "never"}));
    let mut p = Panel::new(app, show);
    p.frame();
    assert!(!p.enabled("Ramp:") && p.enabled("Shift:"));
    p.type_into("Shift:", "75");
    let app = p.app();
    assert_eq!((spec(&app, a).color_shift, spec(&app, b).color_shift), (75.0, 75.0));
}

#[test]
fn ramp_and_reverse_spine_are_dimmed_while_a_selected_key_belongs_to_a_blend_with_no_spine() {
    // A key of each blend is selected, as Direct Selection does: the commands act on the keys'
    // blends, and the second has no spine, so Ramp and Reverse Spine are dimmed.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "createSpine": "never"}));
    let key = |app: &VectorcraftApp, blend: NodeId| match &app.session.active().unwrap().doc.node(blend).unwrap().kind {
        NodeKind::Blend { children, .. } => children[0].id,
        k => panic!("not a blend: {k:?}"),
    };
    let keys = [key(&app, a).0, key(&app, b).0];
    app.run("select.set", json!({"ids": keys})).unwrap();
    assert_eq!(app.session.execute("object.blend.info", &json!({})).unwrap()["target"], "blend");
    let mut p = Panel::new(app, show);
    p.frame();
    assert!(!p.enabled("Ramp:") && !p.enabled("Reverse Spine"));
}

#[test]
fn an_unfinished_steps_or_distance_value_does_not_reach_another_blend() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // Two blends with the same spacing; typing starts on `a`, and `b` is selected before the value is finished.
    let (mut app, a, b) = two_blends(json!({"smooth": true}));
    app.run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    let spacings = |p: &Panel| {
        let app = p.app();
        (spec(&app, a).spacing, spec(&app, b).spacing)
    };
    let unfinished = |p: &mut Panel, name: &str| {
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
    };
    unfinished(&mut p, "Steps:");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    assert_eq!(p.value_role("Steps:", Role::SPIN_BUTTON).as_deref(), Some("5"), "the field shows the other blend's steps");
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spacings(&p), (BlendSpacing::Steps(5), BlendSpacing::Steps(1)), "b takes 1 step, not 3+1");

    p.app().run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
    p.app().run("object.blend.options", json!({"spacing": "distance", "distance": 10})).unwrap();
    p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    p.frame();
    unfinished(&mut p, "Distance:");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spacings(&p), (BlendSpacing::Distance(10.0), BlendSpacing::Distance(1.0)), "b takes 1 pt, not 3+1");
}

#[test]
fn an_unfinished_ramp_or_shift_value_does_not_reach_another_blend() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // Two blends with a spine and the same Ramp and Shift; typing starts on `a`, and `b` is selected before the value
    // is finished.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30, "colorShift": 30})).unwrap();
    let mut p = Panel::new(app, show);
    for name in ["Ramp:", "Shift:"] {
        let value = |s: &BlendSpec| if name == "Ramp:" { s.ease.ramp * 100.0 } else { s.color_shift };
        p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        p.frame();
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
        p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        p.frame();
        assert_ne!(p.value_role(name, Role::SPIN_BUTTON).as_deref(), Some("3+"), "{name} drops the value typed for a");
        p.type_text("1");
        p.key(Key::Enter, Modifiers::NONE);
        let (at_a, at_b) = {
            let app = p.app();
            (value(&spec(&app, a)), value(&spec(&app, b)))
        };
        assert!((at_a - 30.0).abs() < 1e-9 && (at_b - 1.0).abs() < 1e-9, "{name}: a keeps 30, b takes 1, not 3+1: {at_a} {at_b}");
    }
}

#[test]
fn a_disabled_ramp_drops_its_draft_and_does_not_take_focus_when_enabled_again() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, a, b) = two_blends(json!({"smooth": true, "createSpine": "never"}));
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    app.run("object.blend.options", json!({"ramp": 30})).unwrap();
    let (before_a, before_b, depth) = (spec(&app, a), spec(&app, b), undo_depth(&app));
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    assert!(!p.enabled("Ramp:"), "the blend without a spine disables Ramp");
    assert_eq!(spec(&p.app(), a), before_a, "disabling Ramp leaves a's draft uncommitted");
    assert_eq!(spec(&p.app(), b), before_b, "disabling Ramp leaves b unchanged");
    p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
    p.frame();
    p.frame();
    assert!(p.enabled("Ramp:"), "the blend with a spine enables Ramp again");
    assert!(!p.focused_role("Ramp:", Role::SPIN_BUTTON), "enabling Ramp does not return focus to its number field");
    assert!(!p.focused_role("Ramp:", Role::SLIDER), "enabling Ramp does not return focus to its track");
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), a), before_a, "a keeps 30 without an explicit focus move to Ramp");
    assert_eq!(spec(&p.app(), b), before_b, "the draft never changes b");
    assert_eq!(undo_depth(&p.app()), depth, "dropping the draft adds no undo step");
}

#[test]
fn an_unfinished_ramp_or_shift_value_is_gone_when_its_blend_is_selected_again() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // `3+` typed for `a`, `b` selected, then `a` selected again: the field shows a's value, and `1` and Enter give 1.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30, "colorShift": 30})).unwrap();
    let mut p = Panel::new(app, show);
    for name in ["Ramp:", "Shift:"] {
        let value = |s: &BlendSpec| if name == "Ramp:" { s.ease.ramp * 100.0 } else { s.color_shift };
        p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        p.frame();
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
        p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        p.frame();
        p.app().run("select.set", json!({"ids": [a.0]})).unwrap();
        p.frame();
        assert_ne!(p.value_role(name, Role::SPIN_BUTTON).as_deref(), Some("3+"), "{name} drops the value typed for a before b was selected");
        p.type_text("1");
        p.key(Key::Enter, Modifiers::NONE);
        let (at_a, at_b) = {
            let app = p.app();
            (value(&spec(&app, a)), value(&spec(&app, b)))
        };
        assert!((at_a - 1.0).abs() < 1e-9 && (at_b - 30.0).abs() < 1e-9, "{name} a takes 1, not 3+1, and b keeps 30: {at_a} {at_b}");
    }
}

#[test]
fn a_tab_in_the_frame_that_selects_another_blend_drops_the_unfinished_value_and_moves_the_focus_on() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // `12` typed into Ramp for `a` and not committed; `b` is selected and Tab pressed in the same frame. Neither blend
    // takes 12, and the focus leaves Ramp, so the next digits and Enter do not change b's Ramp either.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30, "colorShift": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.key(Key::Tab, Modifiers::NONE);
    p.frame();
    let ramps = |p: &Panel| {
        let app = p.app();
        (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp)
    };
    let (at_a, at_b) = ramps(&p);
    assert!((at_a - 0.3).abs() < 1e-9 && (at_b - 0.3).abs() < 1e-9, "the Tab commits 12 to neither blend: {at_a} {at_b}");
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    let (at_a, at_b) = ramps(&p);
    assert!((at_a - 0.3).abs() < 1e-9 && (at_b - 0.3).abs() < 1e-9, "Ramp keeps 30 on a and b after the Tab: {at_a} {at_b}");
}

#[test]
fn a_shift_tab_to_the_track_while_selecting_another_blend_drops_the_number_draft() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    for name in ["Ramp:", "Shift:"] {
        let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
        app.run("object.blend.options", json!({"ramp": 30, "colorShift": 30})).unwrap();
        app.run("select.set", json!({"ids": [a.0]})).unwrap();
        let mut p = Panel::new(app, show);
        p.click_role(name, Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("12");
        let (before_a, before_b, depth) = {
            let app = p.app();
            (spec(&app, a), spec(&app, b), undo_depth(&app))
        };
        p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
        p.key(Key::Tab, Modifiers::SHIFT);
        assert_eq!(spec(&p.app(), a), before_a, "{name} leaves a unchanged");
        assert_eq!(spec(&p.app(), b), before_b, "{name} drops the draft instead of committing it to b on Shift+Tab");
        assert_eq!(undo_depth(&p.app()), depth, "{name} drops the draft without an undo step");
        assert!(p.focused_role(name, Role::SLIDER), "{name} keeps focus on its track");
        p.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(spec(&p.app(), a), before_a, "{name} leaves a unchanged after the arrow key");
        assert_ne!(spec(&p.app(), b), before_b, "{name} moves b with the focused track's arrow key");
    }
}

#[test]
fn a_click_in_the_frame_that_selects_another_blend_keeps_the_focus_it_gives() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // `12` typed into Ramp for `a` and not committed; `b` is selected and Shift's number field clicked in the same
    // frame. Ramp keeps 30 on both blends, and the typing that follows goes to b's Shift.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30, "colorShift": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    let shift = p.rect_role("Shift:", Role::SPIN_BUTTON).center();
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.press_at_next_frame(shift);
    p.release();
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let (ramp_a, ramp_b, shift_b) = (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp, spec(&app, b).color_shift);
    assert!((ramp_a - 0.3).abs() < 1e-9 && (ramp_b - 0.3).abs() < 1e-9, "Ramp keeps 30 on a and b: {ramp_a} {ramp_b}");
    assert!((shift_b - 7.0).abs() < 1e-9, "the click gives the focus to Shift, which takes 7 on b: {shift_b}");
}

#[test]
fn a_click_on_ramp_while_selecting_another_blend_focuses_its_replacement_number_field() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    let ramp = p.rect_role("Ramp:", Role::SPIN_BUTTON).center();
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.press_at_next_frame(ramp);
    p.release();
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let (at_a, at_b) = (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp);
    assert!((at_a - 0.3).abs() < 1e-9, "a keeps 30 after the draft is dropped: {at_a}");
    assert!((at_b - 0.07).abs() < 1e-9, "the same-row click focuses b's Ramp, which takes 7: {at_b}");
}

#[test]
fn a_same_frame_click_on_ramp_while_selecting_another_blend_focuses_its_replacement_number_field() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    let ramp = p.rect_role("Ramp:", Role::SPIN_BUTTON).center();
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.click_at_next_frame(ramp);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("7");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    let (at_a, at_b) = (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp);
    assert!((at_a - 0.3).abs() < 1e-9, "a keeps 30 after the draft is dropped: {at_a}");
    assert!((at_b - 0.07).abs() < 1e-9, "the same-frame click focuses b's Ramp, which takes 7: {at_b}");
}

#[test]
fn a_secondary_press_on_ramp_while_selecting_another_blend_drops_its_draft_without_taking_focus() {
    use craft::ui::contract::Role;
    use egui::{Event, Key, Modifiers, PointerButton};
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Ramp:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("12");
    let ramp = p.rect_role("Ramp:", Role::SLIDER).center();
    let (before_a, before_b, depth) = {
        let app = p.app();
        (spec(&app, a), spec(&app, b), undo_depth(&app))
    };
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame_with(vec![
        Event::PointerMoved(ramp),
        Event::PointerButton { pos: ramp, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    // The number field keeps the focus it had while the draft was typed: a new edit target drops the draft, not the
    // focus, and a secondary press moves neither.
    assert!(p.focused_role("Ramp:", Role::SPIN_BUTTON), "Ramp's number field keeps the focus");
    assert!(!p.focused_role("Ramp:", Role::SLIDER), "a secondary press does not focus Ramp's track");
    p.frame_with(vec![Event::PointerButton { pos: ramp, button: PointerButton::Secondary, pressed: false, modifiers: Modifiers::NONE }]);
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), a), before_a, "the secondary press leaves a unchanged");
    assert_eq!(spec(&p.app(), b), before_b, "the secondary press drops the draft without committing it to b");
    assert_eq!(undo_depth(&p.app()), depth, "dropping the draft adds no undo step");
}

#[test]
fn a_ramp_drag_ends_and_the_track_keeps_the_focus_across_a_selection_change() {
    use egui::{Key, Modifiers};
    // A Ramp drag on `a`, `b` selected before the release: by the release the drag has ended as one undo step on `a`,
    // with no interaction left open. The track keeps the focus, so an arrow key then changes `b`.
    let (mut app, a, b) = two_blends(json!({"smooth": true, "orientation": "path"}));
    app.run("object.blend.options", json!({"ramp": 30})).unwrap();
    app.run("select.set", json!({"ids": [a.0]})).unwrap();
    let depth = undo_depth(&app);
    let mut p = Panel::new(app, show);
    p.drag_hold_role("Ramp:", craft::ui::contract::Role::SLIDER, egui::vec2(60.0, 0.0));
    assert!(p.app().session.in_interaction(), "the drag is in progress");
    p.app().run("select.set", json!({"ids": [b.0]})).unwrap();
    p.frame();
    p.release();
    assert!(!p.app().session.in_interaction(), "the drag has ended by the release");
    let (dragged, before_b) = {
        let app = p.app();
        (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp)
    };
    assert!(dragged > 0.3, "the drag changed a: {dragged}");
    assert!((before_b - 0.3).abs() < 1e-9, "the drag left b alone: {before_b}");
    assert_eq!(undo_depth(&p.app()), depth + 1, "the drag is one undo step");
    p.key(Key::ArrowRight, Modifiers::NONE);
    let (at_a, at_b) = {
        let app = p.app();
        (spec(&app, a).ease.ramp, spec(&app, b).ease.ramp)
    };
    assert!((at_a - dragged).abs() < 1e-9 && at_b > before_b, "the arrow key changes b, not a: {at_a} {at_b}");
}

#[test]
fn an_unfinished_steps_value_stays_with_its_blend_and_document() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // The same document built twice: the second document's blend has the same id and the same steps as the first's.
    let (mut app, id) = blended();
    app.run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("shape.rectangle", json!({"x": 200, "y": 0, "width": 20, "height": 20})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let other = NodeId(app.run("object.blend.make", json!({"spacing": "steps", "steps": 5})).unwrap()["id"].as_u64().unwrap());
    assert_eq!(other, id, "both documents' blends have the same id");
    app.run("document.activate", json!({"index": 0})).unwrap();
    let mut p = Panel::new(app, show);
    let steps = |p: &mut Panel, index: u64| {
        p.app().run("document.activate", json!({"index": index})).unwrap();
        spec(&p.app(), id).spacing
    };
    let unfinished = |p: &mut Panel| {
        p.click_role("Steps:", Role::SPIN_BUTTON);
        p.key(Key::A, Modifiers::COMMAND);
        p.type_text("3+");
    };

    // With the selection and the document unchanged, the value typed so far is kept: 3+1 gives 4.
    unfinished(&mut p);
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Steps(4), "an unchanged target keeps the typed value");
    p.app().run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();

    // Another document with the same selection drops it.
    unfinished(&mut p);
    p.app().run("document.activate", json!({"index": 1})).unwrap();
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!((steps(&mut p, 0), steps(&mut p, 1)), (BlendSpacing::Steps(5), BlendSpacing::Steps(1)), "the other document takes 1 step");
}

#[test]
fn an_unfinished_steps_value_is_dropped_when_a_targeted_layer_loses_a_blend() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    // Blend `a` on the first artboard and `b` on the second, both at 5 steps, with their layer targeted.
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300, "artboards": 2})).unwrap();
    let blend_at = |app: &mut VectorcraftApp, board: usize| {
        let at = app.session.active().unwrap().doc.artboards[board].rect;
        let ids: Vec<Value> = [0.0, 200.0]
            .map(|x| app.run("shape.rectangle", json!({"x": at.x0 + x, "y": at.y0, "width": 20, "height": 20})).unwrap()["id"].clone())
            .into();
        app.run("select.set", json!({"ids": ids})).unwrap();
        NodeId(app.run("object.blend.make", json!({"spacing": "steps", "steps": 5})).unwrap()["id"].as_u64().unwrap())
    };
    let a = blend_at(&mut app, 0);
    let b = blend_at(&mut app, 1);
    let layer = app.session.active().unwrap().doc.layers[0].id;
    app.run("layer.target", json!({"id": layer.0})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");

    // Locking the first artboard deselects `a`; the layer stays targeted.
    p.app().run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
    {
        let app = p.app();
        let sel = &app.session.active().unwrap().selection;
        assert_eq!((sel.objects.clone(), sel.subjects().to_vec()), (vec![b], vec![layer]), "only b is selected, under the targeted layer");
    }
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    let app = p.app();
    assert_eq!((spec(&app, a).spacing, spec(&app, b).spacing), (BlendSpacing::Steps(5), BlendSpacing::Steps(1)), "b takes 1 step, not 3+1");
}

#[test]
fn an_unfinished_steps_value_is_dropped_when_the_selected_keys_lose_their_blend() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let mut app = app();
    let keys = app.session.active().unwrap().selection.objects.clone();
    app.run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();
    app.run("object.blend.make", json!({"createSpine": "never"})).unwrap();
    app.run("select.set", json!({"ids": keys.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    let mut p = Panel::new(app, show);
    assert_eq!(info(&p)["target"], "blend");
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");

    p.app().run("object.blend.release", json!({})).unwrap();
    assert_eq!(p.app().session.active().unwrap().selection.objects, keys, "Release keeps the same keys selected");
    assert_eq!(info(&p)["target"], "defaults");
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(info(&p)["steps"], 1, "the new-blend defaults take 1 step, not 3+1");
}

#[test]
fn an_unfinished_steps_value_is_dropped_by_file_revert() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, id) = blended();
    app.run("object.blend.options", json!({"spacing": "steps", "steps": 5})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("blend-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Blend.vectorcraft")})).unwrap();
    // An unsaved change for Revert to undo, leaving the blend as saved.
    app.run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    let mut p = Panel::new(app, show);
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");

    // The restored document has the same blend and, selected again, the same selection.
    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [id.0]})).unwrap();
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), id).spacing, BlendSpacing::Steps(1), "Revert drops the unfinished value");
}

#[test]
fn an_unfinished_steps_value_does_not_reach_a_blend_that_takes_a_canceled_groups_blend_id() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let blend = |app: &mut VectorcraftApp| {
        let ids: Vec<Value> =
            [0, 200].map(|x| app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone()).into();
        app.run("select.set", json!({"ids": ids})).unwrap();
        let id = app.run("object.blend.make", json!({"spacing": "steps", "steps": 5})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        NodeId(id.as_u64().unwrap())
    };
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    let first = blend(&mut app);
    let mut p = Panel::new(app, show);
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");

    // Canceling the group removes the blend; the same art made again gives a blend with its id and steps.
    p.app().run("edit.undoGroup.end", json!({"cancel": true})).unwrap();
    let second = blend(&mut p.app());
    assert_eq!(second, first, "the new blend takes the canceled group's blend's node ID");
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), second).spacing, BlendSpacing::Steps(1), "the new blend takes 1 step, not 3+1");
}

#[test]
fn an_unfinished_steps_value_does_not_reach_a_blend_that_takes_a_canceled_previews_blend_id() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let mut app = app();
    let params = json!({"spacing": "steps", "steps": 5});
    app.session.begin_interaction("Blend").unwrap();
    let first = NodeId(app.session.preview("object.blend.make", &params).unwrap()["id"].as_u64().unwrap());
    let mut p = Panel::new(app, show);
    p.click_role("Steps:", Role::SPIN_BUTTON);
    p.key(Key::A, Modifiers::COMMAND);
    p.type_text("3+");

    // Canceling the preview restores the selected rectangles and frees the blend's node ID without a history restore.
    {
        let mut app = p.app();
        let st = app.session.active().unwrap();
        let (rollbacks, restores) = (st.rollbacks, st.history_restores);
        app.session.cancel_interaction().unwrap();
        let st = app.session.active().unwrap();
        assert!(st.rollbacks > rollbacks, "canceling the preview advances the rollback count");
        assert_eq!(st.history_restores, restores, "canceling the preview leaves the history restore count unchanged");
    }
    let second = NodeId(p.app().run("object.blend.make", params).unwrap()["id"].as_u64().unwrap());
    assert_eq!(second, first, "the new blend takes the canceled preview's blend's node ID");
    p.app().run("select.set", json!({"ids": [second.0]})).unwrap();
    p.frame();
    p.type_text("1");
    p.key(Key::Enter, Modifiers::NONE);
    assert_eq!(spec(&p.app(), second).spacing, BlendSpacing::Steps(1), "the new blend takes 1 step, not 3+1");
}

#[test]
fn an_unfinished_steps_ramp_or_shift_value_is_dropped_by_undo_and_redo() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    let (mut app, id) = pathed();
    let reset = json!({"spacing": "steps", "steps": 5, "ramp": 30, "colorShift": 30});
    app.run("object.blend.options", reset.clone()).unwrap();
    let mut p = Panel::new(app, show);
    for name in ["Steps:", "Ramp:", "Shift:"] {
        let value = |s: &BlendSpec| match name {
            "Steps:" => match s.spacing {
                BlendSpacing::Steps(n) => f64::from(n),
                _ => f64::NAN,
            },
            "Ramp:" => s.ease.ramp * 100.0,
            _ => s.color_shift,
        };
        for cmd in ["edit.undo", "edit.redo"] {
            // A change elsewhere for Undo or Redo to replace, leaving the blend as it is.
            p.app().run("shape.rectangle", json!({"x": 100, "y": 200, "width": 20, "height": 20})).unwrap();
            if cmd == "edit.redo" {
                p.app().run("edit.undo", json!({})).unwrap();
            }
            p.app().run("select.set", json!({"ids": [id.0]})).unwrap();
            p.frame();
            p.click_role(name, Role::SPIN_BUTTON);
            p.key(Key::A, Modifiers::COMMAND);
            p.type_text("3+");

            // The restored document has the same blend and, selected again, the same selection.
            p.app().run(cmd, json!({})).unwrap();
            p.app().run("select.set", json!({"ids": [id.0]})).unwrap();
            p.frame();
            p.type_text("1");
            p.key(Key::Enter, Modifiers::NONE);
            let at = value(&spec(&p.app(), id));
            assert!((at - 1.0).abs() < 1e-9, "{name}: {cmd} drops the unfinished value, so the blend takes 1, not 3+1: {at}");
            p.app().run("object.blend.options", reset.clone()).unwrap();
        }
    }
}
