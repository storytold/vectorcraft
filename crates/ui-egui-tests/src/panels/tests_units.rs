//! Preferences ▸ Units: the General unit in the Transform panel, the Control bar, dialogs and the
//! Preferences dialog; the Type unit in the Character panel; the change showing in the next frame.

use serde_json::json;
use vectorcraft_doc::Unit;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;

include!("../../../ui-egui/src/tests/support/panels/tests_units.rs");

/// A workspace with its own Type unit shows type sizes in it, a workspace without one shows them in
/// Preferences ▸ Units ▸ Type, and switching back brings the workspace's unit back.
#[test]
fn the_character_panel_shows_type_in_the_current_workspaces_unit() {
    let mut app = app_with_rect();
    let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].clone();
    run(&mut app, "select.set", json!({ "ids": [id] }));
    app.run("window.workspace.new", json!({"name": "Type in mm"})).unwrap();
    app.run("window.workspace.setUnits", json!({"type": "Millimeters"})).unwrap();
    let mut p = Panel::new(app, character::show);
    assert!(reads(p.value("Font size"), Unit::Millimeters, 24.0), "{:?}", p.value("Font size"));
    p.app().run("window.workspace", json!({"name": "Essentials"})).unwrap();
    p.frame();
    assert!(reads(p.value("Font size"), Unit::Points, 24.0), "Essentials follows Preferences: {:?}", p.value("Font size"));
    p.app().run("window.workspace", json!({"name": "Type in mm"})).unwrap();
    p.frame();
    assert!(reads(p.value("Font size"), Unit::Millimeters, 24.0), "{:?}", p.value("Font size"));
    assert_eq!(p.app().session.prefs.units_type, "points", "the preference stays");
}

/// The Stroke panel's Weight shows the stroke unit's decimals, three in points and four in millimeters.
#[test]
fn the_stroke_weight_shows_the_stroke_units_decimals() {
    let mut app = app_with_rect();
    run(&mut app, "stroke.set", json!({"weight": 1.125}));
    let mut p = Panel::new(app, stroke::show);
    assert_eq!(p.value("Weight"), Some("1.125 pt".to_owned()));
    p.app().run("prefs.set", json!({"key": "unitsStroke", "value": "millimeters"})).unwrap();
    p.frame();
    assert_eq!(p.value("Weight"), Some("0.3969 mm".to_owned()));
}

#[test]
fn character_font_size_and_leading_use_separate_units() {
    let mut app = app_with_rect();
    let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "日本語", "size": 24}))["id"].clone();
    run(&mut app, "select.set", json!({"ids": [id]}));
    run(&mut app, "text.setStyle", json!({"leading": 32}));
    run(&mut app, "prefs.set", json!({"key": "unitsType", "value": "Q"}));
    run(&mut app, "prefs.set", json!({"key": "unitsAsianType", "value": "Ha"}));
    let mut panel = Panel::new(app, character::show);
    assert!(reads(panel.value("Font size"), Unit::Q, 24.0), "{:?}", panel.value("Font size"));
    assert!(reads(panel.value("Leading"), Unit::Ha, 32.0), "{:?}", panel.value("Leading"));
    panel.type_into("Leading", "20");
    let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(id).unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected type") };
    assert!((text.first_style().leading.unwrap() - 20.0 * 72.0 / 101.6).abs() < 0.0001);
    assert_eq!(text.first_style().size, 24.0);
    drop(app);
    panel.type_into("Font size", "13H");
    let app = panel.app();
    let node = app.session.active().unwrap().doc.node(id).unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected type") };
    assert!((text.first_style().size - Unit::Ha.to_pt(13.0)).abs() < 0.0001);
}

/// Properties › Transform in a document in millimeters: a width of 2 typed for a 1.06 mm (3 pt)
/// rectangle with a 1 pt stroke gives 2 mm, and on a rectangle aligned to the pixel grid, which
/// takes whole points, the whole size nearest it (6 pt, 2.12 mm) rather than 5 pt (1.76 mm).
#[test]
fn a_typed_millimeter_width_gives_the_nearest_size_a_pixel_aligned_rectangle_takes() {
    for (aligned, pt) in [(false, 72.0 / 25.4 * 2.0), (true, 6.0)] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        run(&mut app, "file.new", json!({"width": 200, "height": 200, "units": "Millimeters"}));
        general_mm(&mut app);
        let id = run(&mut app, "shape.rectangle", json!({"x": 10.3, "y": 10.2, "width": 3.0047, "height": 20}))["id"].clone();
        run(&mut app, "select.set", json!({ "ids": [id] }));
        run(&mut app, "stroke.set", json!({"weight": 1}));
        if aligned {
            run(&mut app, "object.setPixelAligned", json!({"on": true}));
        }
        let mut p = Panel::new(app, crate::panels::properties::show);
        assert!(reads(p.value("Width"), Unit::Millimeters, 3.0), "aligned {aligned}: {:?}", p.value("Width"));
        p.type_into("Width", "2");
        let width = p.app().selection_box().unwrap().rect.width();
        assert!((width - pt).abs() < 1e-9, "aligned {aligned}: {width} pt");
        assert!(reads(p.value("Width"), Unit::Millimeters, pt), "aligned {aligned}: {:?}", p.value("Width"));
    }
}

#[test]
fn preferences_type_increments_follow_external_bare_points_changes() {
    let key = "numbersWithoutUnitsArePoints";
    for points in [true, false] {
        let mut app = app_with_rect();
        run(&mut app, "prefs.set", json!({"values": {"unitsType": "picas", key: !points}}));
        crate::prefs_dialog::open(&mut app, Some("Type"));
        let mut panel = Panel::new(app, crate::prefs_dialog::show);
        run(&mut panel.app(), "prefs.set", json!({"key": key, "value": points}));
        panel.frame();
        panel.type_into("Size/Leading", "3");
        let expected = if points { 3.0 } else { 36.0 };
        assert_eq!(panel.app().session.prefs.type_size_increment, expected);
        assert_eq!(panel.app().session.prefs.numbers_without_units_are_points, points);

        crate::prefs_dialog::open(&mut panel.app(), Some("Type"));
        assert!(panel.app().run("prefs.set", json!({"key": key, "value": "invalid"})).is_err());
        panel.type_into("Baseline Shift", "3");
        assert_eq!(panel.app().session.prefs.baseline_shift_increment, expected);
    }
}

#[test]
fn character_picas_respect_bare_points_and_explicit_units() {
    for points in [true, false] {
        let mut app = app_with_rect();
        let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [id]}));
        run(&mut app, "text.setStyle", json!({"leading": 32}));
        run(
            &mut app,
            "prefs.set",
            json!({"values": {
                "unitsType": "picas", "unitsAsianType": "picas", "numbersWithoutUnitsArePoints": points
            }}),
        );
        let mut panel = Panel::new(app, character::show);
        let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
        for field in ["Leading", "Font size", "Baseline shift"] {
            for (input, expected) in [("12", if points { 12.0 } else { 144.0 }), ("2p0", 24.0), ("invalid", 24.0)] {
                panel.type_into(field, input);
                let app = panel.app();
                let node = app.session.active().unwrap().doc.node(id).unwrap();
                let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected text") };
                let style = text.first_style();
                let actual = match field {
                    "Leading" => style.leading.unwrap(),
                    "Font size" => style.size,
                    _ => style.baseline_shift,
                };
                assert!((actual - expected).abs() < 0.0001, "{field}, points={points}, input={input}: {actual}");
            }
        }
    }
}
