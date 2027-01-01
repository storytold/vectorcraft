//! Preferences ▸ Units: the General unit in the Transform panel, the Control bar, dialogs and the
//! Preferences dialog; the Type unit in the Character panel; the change showing in the next frame.

use serde_json::{Value, json};
use vectorcraft_doc::Unit;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;
use craft::ui::dialog::StackDialog;
use craft::ui::patterns::form_dialogs::HostedParamDialog;

include!("../tests/support/panels/tests_units.rs");

fn bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    transform::object_bar_fields(app, ui, transform::panel_groups());
}

#[test]
fn panels_show_millimetres_after_the_preference_changes() {
    let mut p = Panel::new(app_with_rect(), transform::show);
    assert!(reads(p.value("Width"), Unit::Points, 100.0), "points first: {:?}", p.value("Width"));
    general_mm(&mut p.app());
    // The next frame: no restart, nothing cached.
    p.frame();
    assert!(reads(p.value("Width"), Unit::Millimeters, 100.0), "Transform panel: {:?}", p.value("Width"));
    let mut app = app_with_rect();
    general_mm(&mut app);
    let mut b = Panel::new(app, bar);
    assert!(reads(b.value("Width"), Unit::Millimeters, 100.0), "Control bar: {:?}", b.value("Width"));
    // Document Setup back to points: everything follows the document.
    run(&mut b.app(), "document.setUnits", json!({"units": "Points"}));
    b.frame();
    assert!(reads(b.value("Width"), Unit::Points, 100.0), "{:?}", b.value("Width"));
}

#[test]
fn type_sizes_follow_units_type() {
    let mut app = app_with_rect();
    let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].clone();
    run(&mut app, "select.set", json!({ "ids": [id] }));
    general_mm(&mut app);
    let mut p = Panel::new(app, character::show);
    assert_eq!(character::type_unit(&p.app()), character::doc_unit(Unit::Points), "General leaves type alone");
    assert!(reads(p.value("Font size"), Unit::Points, 24.0), "{:?}", p.value("Font size"));
    p.app().run("prefs.set", json!({"key": "unitsType", "value": "inches"})).unwrap();
    p.frame();
    assert_eq!(character::type_unit(&p.app()), character::doc_unit(Unit::Inches));
    assert!(reads(p.value("Font size"), Unit::Inches, 24.0), "{:?}", p.value("Font size"));
}

/// A hexagon with 30 mm sides stands 51.96 mm wide and 60 mm high; turned 90°, it shows 60 mm wide and 51.96 mm
/// high in the Transform panel, Properties and the Control bar, and a height typed there sets the height it takes on
/// the page while the width stays.
#[test]
fn a_quarter_turn_shows_and_takes_the_size_on_the_page() {
    let side = 72.0 / 25.4 * 30.0;
    let (narrow, tall) = (side * 3f64.sqrt(), 2.0 * side);
    type Show = fn(&mut VectorcraftApp, &mut Ui);
    let shows: [(&str, Show); 3] = [("Transform", transform::show), ("Properties", crate::panels::properties::show), ("Control bar", bar)];
    for (name, show) in shows {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        run(&mut app, "file.new", json!({"width": 300, "height": 300, "units": "Millimeters"}));
        general_mm(&mut app);
        run(&mut app, "shape.polygon", json!({"cx": 150, "cy": 150, "radius": side, "sides": 6}));
        let mut p = Panel::new(app, show);
        // The Control bar spans the window.
        p.room(egui::vec2(1600.0, 400.0));
        let size = |p: &Panel| (p.value("Width"), p.value("Height"));
        let (w, h) = size(&p);
        assert!(reads(w.clone(), Unit::Millimeters, narrow) && reads(h.clone(), Unit::Millimeters, tall), "{name}: {w:?} x {h:?}");
        p.app().run("object.rotate", json!({"angle": 90})).unwrap();
        p.frame();
        let (w, h) = size(&p);
        assert!(reads(w.clone(), Unit::Millimeters, tall) && reads(h.clone(), Unit::Millimeters, narrow), "{name}: {w:?} x {h:?}");
        p.type_into("Height", "40");
        let b = p.app().session.selection_page_bounds().unwrap();
        let mm = |v: f64| Unit::Millimeters.from_pt(v);
        assert!((mm(b.height()) - 40.0).abs() < 1e-6 && (mm(b.width()) - 60.0).abs() < 1e-6, "{name}: {b:?}");
        assert!(reads(p.value("Height"), Unit::Millimeters, b.height()), "{name}: {:?}", p.value("Height"));
    }
}

#[test]
fn bar_font_size_respects_bare_points_in_picas() {
    for points in [true, false] {
        let mut app = app_with_rect();
        let id = run(&mut app, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].clone();
        run(&mut app, "select.set", json!({"ids": [id]}));
        run(&mut app, "prefs.set", json!({"values": {"unitsType": "picas", "numbersWithoutUnitsArePoints": points}}));
        let mut panel = Panel::new(app, character::task_bar);
        let id = vectorcraft_doc::NodeId(id.as_u64().unwrap());
        for (input, expected) in [("12", if points { 12.0 } else { 144.0 }), ("2p0", 24.0), ("invalid", 24.0)] {
            panel.type_into("Font Size", input);
            let app = panel.app();
            let node = app.session.active().unwrap().doc.node(id).unwrap();
            let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected text") };
            assert!((text.first_style().size - expected).abs() < 0.0001, "points={points}, input={input}");
        }
    }
}

/// In a document in picas, a number typed without a unit into X, Y, W or H is in points while Numbers Without Units Are
/// Points is on and in picas while it is off. A typed unit counts either way.
#[test]
fn transform_fields_read_bare_numbers_in_picas_by_the_preference() {
    type Show = fn(&mut VectorcraftApp, &mut Ui);
    let places: [(&str, Show); 3] = [("Transform", transform::show), ("Properties", crate::panels::properties::show), ("Control bar", bar)];
    for (place, show) in places {
        for (points, bare) in [(true, 12.0), (false, 144.0)] {
            let mut app = app_with_rect();
            run(&mut app, "document.setUnits", json!({"units": "Picas"}));
            run(&mut app, "prefs.set", json!({"key": "numbersWithoutUnitsArePoints", "value": points}));
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(1600.0, 400.0));
            let typed = [
                ("Width", "12", bare),
                ("Width", "2p0", 24.0),
                ("Height", "12", bare),
                ("Height", "30 pt", 30.0),
                ("X position", "12", bare),
                ("Y position", "12", bare),
            ];
            for (field, text, expected) in typed {
                panel.type_into(field, text);
                let bounds = panel.app().session.selection_page_bounds().expect("the rectangle stays selected");
                let center = bounds.center();
                let got = match field {
                    "Width" => bounds.width(),
                    "Height" => bounds.height(),
                    "X position" => center.x,
                    _ => center.y,
                };
                assert!((got - expected).abs() < 1e-6, "{place}, {field} {text}, points={points}: {got} pt");
            }
        }
    }
}
