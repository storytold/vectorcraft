//! Preferences ▸ Units: the General unit in the Transform panel, the Control bar, dialogs and the
//! Preferences dialog; the Type unit in the Character panel; the change showing in the next frame.

use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;
use craft::ui::dialog::StackDialog;
use craft::ui::patterns::form_dialogs::HostedParamDialog;

include!("../../../ui-egui/src/tests/support/panels/tests_units.rs");

/// Runs menu command `id` as a click on its item does, in a window, so a dialog it opens has a host.
pub(crate) fn run_menu(app: &mut VectorcraftApp, id: &str) {
    if app.ui_ctx().is_none() {
        app.adopt_context(&crate::testing::ui_context());
    }
    crate::menus::invoke(app, id, json!({}));
}

#[test]
fn dialog_lengths_show_in_the_general_unit() {
    let mut app = app_with_rect();
    general_mm(&mut app);
    // The dialog keeps its lengths in points; its fields draw them in the unit, so the window draws it.
    let mut window = Panel::new(app, |app, ui| app.ui(ui));
    window.room(egui::vec2(1440.0, 900.0));
    run_menu(&mut window.app(), "object.move");
    window.frame();
    assert!(reads(window.value("Horizontal"), Unit::Millimeters, 0.0), "Move: {:?}", window.value("Horizontal"));
    // A typed unit wins; the move is in points.
    window.focus("Horizontal");
    window.key(egui::Key::A, egui::Modifiers::COMMAND);
    window.type_text("10 mm");
    window.key(egui::Key::Tab, egui::Modifiers::NONE);
    confirm_dialog(&mut window.app());
    // The Move dialog holds its OK, so it leaves the stack in the next frame.
    window.frame();
    let square = {
        let app = window.app();
        let st = app.session.active().unwrap();
        let b = st.doc.bounds_of(&st.selection.objects, false).unwrap();
        assert!((b.x0 - (10.0 + 10.0 * 72.0 / 25.4)).abs() < 1e-6, "{b:?}");
        st.selection.objects[0].0
    };
    // A shape tool's size dialog and an effect's distances, drawn in the window. The Control bar and the panels name
    // their fields as the dialogs do, so the dialog shows its length where nothing selected shows the same one.
    run(&mut window.app(), "select.set", json!({"ids": []}));
    crate::dialogs::open_tool_dialog(&mut window.app(), "rectangle", json!({"x": 0, "y": 0}));
    window.frame();
    let shows_mm = |window: &Panel, pt: f64| window.shows_value_with(|v| reads(Some(v.to_owned()), Unit::Millimeters, pt));
    assert!(shows_mm(&window, 100.0), "Rectangle");
    cancel_dialog(&mut window.app());
    run(&mut window.app(), "select.set", json!({"ids": [square]}));
    window.app().run("effect.dialog", json!({"effect": "stylize.dropShadow"})).unwrap();
    window.frame();
    let x = vectorcraft_effects::default_params("stylize.dropShadow").unwrap()["x"].as_f64().unwrap();
    assert!(shows_mm(&window, x), "Drop Shadow");
    cancel_dialog(&mut window.app());
}

/// The dialog that playback shows for a recorded step has a shape's size in the General unit and a stroke's weight in
/// the Stroke unit.
#[test]
fn a_recorded_steps_distances_show_in_their_units() {
    use super::actions::tests_support::{action, push_set, set_dialog};
    use craft::ui::patterns::form_dialogs::HostedParamDialog;
    let mut app = app_with_rect();
    general_mm(&mut app);
    app.run("prefs.set", json!({"key": "unitsStroke", "value": "inches"})).unwrap();
    app.ui.actions = Default::default();
    let rectangle = action("Draw", &[("shape.rectangle", json!({"x": 0, "y": 0, "width": 37, "height": 41}))]);
    let each = |relative: bool| action("Each", &[("object.transformEach", json!({"relative": relative, "scaleH": 53, "moveH": 43}))]);
    // A command with a dialog of its own, which shows its distances in the General unit.
    let dashes = action("Dashes", &[("addon.pathtools.divideDashes", json!({"dash": 47, "gap": 59}))]);
    push_set(&mut app, "Set", vec![rectangle, action("Stroke", &[("stroke.set", json!({"weight": 7}))]), each(false), each(true), dashes]);
    app.run(actions::STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    let mut window = Panel::new(app, |app, ui| app.ui(ui));
    window.room(egui::vec2(1440.0, 900.0));
    // Transform Each's scales are sizes when they are absolute, and percentages when they are relative.
    let mm = Unit::Millimeters;
    let cases = [
        (0, mm, [37.0, 41.0], true),
        (1, Unit::Inches, [7.0, 7.0], true),
        (2, mm, [43.0, 53.0], true),
        (3, mm, [43.0, 53.0], false),
        (4, mm, [47.0, 59.0], true),
    ];
    for (at, unit, distances, second) in cases {
        actions::play(&mut window.app(), 0, at).unwrap();
        window.frame();
        let shown = distances.map(|pt| window.shows_value_with(|v| reads(Some(v.to_owned()), unit, pt)));
        assert_eq!(shown, [true, second], "action {at}: {distances:?} pt in {unit:?}");
        if at == 3 {
            // The unit follows the dialog's own Relative box.
            set_dialog::<HostedParamDialog>(&mut window.app(), "relative", json!(false));
            window.frame();
            assert!(window.shows_value_with(|v| reads(Some(v.to_owned()), mm, 53.0)), "an absolute scale is a size");
        }
        cancel_dialog(&mut window.app());
        // The frame after the close still began with the dialog's layer shown.
        window.frame();
        window.frame();
    }
}

/// A step recorded with a whole number shows the fraction that is typed in its place.
#[test]
fn a_recorded_steps_whole_number_takes_a_fraction() {
    use super::actions::tests_support::{action, push_set, set_dialog};
    let mut app = app_with_rect();
    app.ui.actions = Default::default();
    push_set(&mut app, "Set", vec![action("Turn", &[("object.rotate", json!({"angle": 45}))])]);
    app.run(actions::STEP_DIALOGS, json!({"set": 0, "dialog": true})).unwrap();
    let mut window = Panel::new(app, |app, ui| app.ui(ui));
    window.room(egui::vec2(1440.0, 900.0));
    actions::play(&mut window.app(), 0, 0).unwrap();
    window.frame();
    set_dialog::<HostedParamDialog>(&mut window.app(), "angle", json!(22.5));
    window.frame();
    assert!(window.shows_value_with(|v| v.starts_with("22.5")), "{:?}", window.values());
}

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

#[test]
fn the_preferences_dialog_shows_the_documents_units() {
    let mut app = app_with_rect();
    run(&mut app, "document.setUnits", json!({"units": "Millimeters"}));
    crate::prefs_dialog::open(&mut app, Some("General"));
    assert_eq!(crate::prefs_dialog::fields(&app).unwrap()["unitsGeneral"], json!("millimeters"));
    let inc = app.session.prefs.keyboard_increment;
    let mut p = Panel::new(app, crate::prefs_dialog::show);
    assert!(reads(p.value("Keyboard Increment"), Unit::Millimeters, inc), "Keyboard Increment in mm: {:?}", p.value("Keyboard Increment"));
    // Choosing another General unit in the dialog shows at once, and OK applies it.
    crate::prefs_dialog::set_field(&mut p.app(), "unitsGeneral", json!("inches")).unwrap();
    p.frame();
    assert!(reads(p.value("Keyboard Increment"), Unit::Inches, inc), "{:?}", p.value("Keyboard Increment"));
    crate::prefs_dialog::confirm(&mut p.app()).unwrap();
    let app = p.app();
    assert_eq!(app.session.active().unwrap().doc.units, Unit::Inches);
    assert_eq!(app.session.prefs.units_general, "inches");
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
fn preferences_type_increments_follow_q_in_the_live_draft() {
    let mut app = app_with_rect();
    crate::prefs_dialog::open(&mut app, Some("Type"));
    let size = app.session.prefs.type_size_increment;
    let baseline = app.session.prefs.baseline_shift_increment;
    let mut panel = Panel::new(app, crate::prefs_dialog::show);
    assert!(reads(panel.value("Size/Leading"), Unit::Points, size));
    crate::prefs_dialog::set_field(&mut panel.app(), "unitsType", json!("q")).unwrap();
    panel.frame();
    assert!(reads(panel.value("Size/Leading"), Unit::Q, size));
    assert!(reads(panel.value("Baseline Shift"), Unit::Q, baseline));
    crate::prefs_dialog::set_field(&mut panel.app(), "unitsType", json!("ha")).unwrap();
    panel.frame();
    assert!(reads(panel.value("Size/Leading"), Unit::Points, size));
    assert!(crate::prefs_dialog::confirm(&mut panel.app()).is_err());
    assert_eq!(panel.app().session.prefs.units_type, "points");
    assert_eq!(panel.app().session.prefs.type_size_increment, size);
    crate::prefs_dialog::set_field(&mut panel.app(), "unitsType", json!("q")).unwrap();
    panel.frame();
    panel.type_into("Size/Leading", "8");
    assert!((panel.app().session.prefs.type_size_increment - Unit::Q.to_pt(8.0)).abs() < 0.0001);
    assert_eq!(panel.app().session.prefs.baseline_shift_increment, baseline);
}

#[test]
fn preferences_type_increments_use_the_draft_bare_points_setting() {
    let key = "numbersWithoutUnitsArePoints";
    for points in [true, false] {
        let mut app = app_with_rect();
        run(&mut app, "prefs.set", json!({"values": {"unitsType": "picas", key: points}}));
        crate::prefs_dialog::open(&mut app, Some("Type"));
        let mut panel = Panel::new(app, crate::prefs_dialog::show);
        crate::prefs_dialog::set_field(&mut panel.app(), key, json!(points)).unwrap();
        run(&mut panel.app(), "prefs.set", json!({"key": key, "value": !points}));
        panel.frame();
        panel.type_into("Size/Leading", "2");
        let expected = if points { 2.0 } else { 24.0 };
        assert_eq!(panel.app().session.prefs.type_size_increment, expected);
        assert_eq!(panel.app().session.prefs.numbers_without_units_are_points, points);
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
