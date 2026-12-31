use super::*;
use craft::ui::testing::Fixture;
use egui::{Color32, Ui};
use egui::{Key, Modifiers};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};
use vectorcraft_effects::CURVE_POINT_LIMIT;
use vectorcraft_effects::addons::duotone::MAX_CURVE_POINTS;

#[test]
fn display_rails_keep_their_srgb_colors_in_wide_working_spaces() {
    use vectorcraft_color::cms;

    let samples =
        || SLIDERS.iter().map(|slider| (0..RAIL_STOPS).map(|k| slider.4(k as f32 / (RAIL_STOPS - 1) as f32)).collect::<Vec<_>>()).collect::<Vec<_>>();
    let in_space = |profile: &str| {
        let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), samples)
    };
    let srgb = in_space(cms::SRGB);
    assert_eq!(srgb[2][6], Color32::from_rgb(230, 46, 46), "the hue rail shows the adjustment's red midpoint");
    assert_eq!(in_space(cms::PROPHOTO_RGB), srgb);
    assert_eq!(in_space(cms::DISPLAY_P3), srgb);
}

#[test]
fn graph_escape_restores_the_curve_during_a_held_drag() {
    for (levels, limit) in [(255, CURVE_POINT_LIMIT), (100, MAX_CURVE_POINTS)] {
        let original = format!("0,0 {},{} {levels},{levels}", levels / 2, levels / 2);
        let stored = Rc::new(RefCell::new(original.clone()));
        let shown = Rc::clone(&stored);
        let mut fixture = Fixture::new(move |ui| {
            let value = Value::String(shown.borrow().clone());
            let pts = curve_points_of(levels, Some(&value));
            if let Some(text) = curve_body(ui, levels, limit, &pts).1 {
                *shown.borrow_mut() = text;
            }
        });
        fixture.room(egui::vec2(480.0, 600.0)).settle();
        let from = fixture.by_label("Point 2 of 3").expect("the interior curve point").center();
        let by = egui::vec2(0.0, -30.0);
        fixture.drag_hold_at(from, by).settle();
        assert_ne!(*stored.borrow(), original, "a held graph drag previews its new points");
        fixture.key(Key::Escape, Modifiers::NONE).settle();
        fixture.release_at(from + by).settle();
        assert_eq!(*stored.borrow(), original, "Escape before release restores the opening curve");

        let from = fixture.by_label("Point 2 of 3").unwrap().center();
        fixture.drag_hold_at(from, by).settle();
        let committed = stored.borrow().clone();
        assert_ne!(committed, original);
        fixture.release_at(from + by).settle();
        assert_eq!(*stored.borrow(), committed, "releasing the drag keeps the new curve");
        fixture.key(Key::Escape, Modifiers::NONE).settle();
        assert_eq!(*stored.borrow(), committed, "Escape after release leaves the committed curve");
    }
}

#[test]
fn hue_saturation_ok_applies_without_leaked_effect_key() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use serde_json::json;
    use vectorcraft_doc::NodeId;

    fn draw(app: &mut crate::VectorcraftApp, ui: &mut Ui) {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        super::super::host::pump(app, ui.ctx());
    }

    fn hue_of(app: &crate::VectorcraftApp, id: NodeId) -> f64 {
        app.session
            .active()
            .unwrap()
            .doc
            .node(id)
            .unwrap()
            .appearance
            .effects
            .iter()
            .find(|effect| effect.id == "adjust.hueSaturation")
            .unwrap()
            .params["hue"]
            .as_f64()
            .unwrap()
    }

    let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
    let mut panel = Panel::new(app, draw);
    panel.room(egui::vec2(800.0, 600.0));
    panel.app().run("effect.dialog", json!({"effect": "adjust.hueSaturation", "item": null})).unwrap();
    panel.frame();
    panel.click_role("Hue", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("20");
    panel.key(Key::Enter, Modifiers::NONE);
    assert!(panel.app().effect_dialogs.effect.is_none(), "Enter confirms Hue/Saturation and closes the dialog");
    assert_eq!(hue_of(&panel.app(), id), 20.0);
    let stored = panel
        .app()
        .session
        .active()
        .unwrap()
        .doc
        .node(id)
        .unwrap()
        .appearance
        .effects
        .iter()
        .find(|effect| effect.id == "adjust.hueSaturation")
        .unwrap()
        .params
        .clone();
    assert!(stored.get("effect").is_none() && stored.get("sliders").is_none(), "no UI-only keys leak into effect params: {stored}");
}

#[test]
fn points_escape_restores_the_curve_after_live_typing() {
    // The same body edits Curves in 255 levels and each Duotone tone in 100 levels.
    for (levels, limit) in [(255, CURVE_POINT_LIMIT), (100, MAX_CURVE_POINTS)] {
        let original = format!("0,0 {levels},{levels}");
        let changed = format!("0,0 {},{levels} {levels},{levels}", levels / 2);
        let stored = Rc::new(RefCell::new(original.clone()));
        let shown = Rc::clone(&stored);
        let mut fixture = Fixture::new(move |ui| {
            let value = Value::String(shown.borrow().clone());
            let pts = curve_points_of(levels, Some(&value));
            if let Some(text) = curve_body(ui, levels, limit, &pts).1 {
                *shown.borrow_mut() = text;
            }
        });
        fixture.room(egui::vec2(480.0, 600.0)).settle();
        let points = fixture.by_label("Points").expect("curve Points field");
        fixture.click(&points).key(Key::A, Modifiers::COMMAND).type_text(&changed).settle();
        assert_eq!(*stored.borrow(), changed, "typing updates the live curve");
        fixture.key(Key::Escape, Modifiers::NONE).settle();
        assert_eq!(*stored.borrow(), original, "Escape restores the curve before typing began");

        let points = fixture.by_label("Points").unwrap();
        fixture.click(&points).key(Key::A, Modifiers::COMMAND).type_text(&changed).key(Key::Enter, Modifiers::NONE).settle();
        assert_eq!(*stored.borrow(), changed, "a committed edit keeps the new curve");
        fixture.key(Key::Escape, Modifiers::NONE).settle();
        assert_eq!(*stored.borrow(), changed, "Escape after commit cannot undo the accepted curve");

        let invalid = format!("0,0 {levels},{}", levels + 1);
        let points = fixture.by_label("Points").unwrap();
        fixture.click(&points).key(Key::A, Modifiers::COMMAND).type_text(&invalid).key(Key::Enter, Modifiers::NONE).settle();
        assert_eq!(*stored.borrow(), changed, "committing an out-of-range point preserves the curve at {levels} levels");
    }
}
