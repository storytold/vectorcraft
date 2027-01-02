use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::addons::parametric_shape::ShapeKind;

use super::{KIND, readout};
use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel;

include!("../../tests/support/addons/pathtools/tests.rs");

#[test]
fn the_inspector_shows_the_selected_anchor_and_its_buttons_edit() {
    let mut app = app();
    let r = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}], "closed": false})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    let none = readout(&app);
    assert_eq!((none.count, none.anchor.is_none()), (0, true), "nothing selected: the hint state");
    app.session
        .select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    let origin = app.ruler_origin();
    let shown = readout(&app);
    assert_eq!(shown.count, 1);
    let a = shown.anchor.expect("the selected anchor");
    assert_eq!((a.x, a.y), (110.0 - origin.x, 10.0 - origin.y), "positions are less the ruler origin");
    assert_eq!((a.lengths, a.angles), ([0.0, 0.0], [None, None]), "a zero-length handle has no angle");
    // Make Smooth gives the anchor handles, which the readout then shows.
    app.run("addon.pathtools.smooth", json!({})).unwrap();
    let a = readout(&app).anchor.unwrap();
    // test-lint: allow all-unguarded the readout always holds two handle lengths and two angles
    assert!(a.lengths.iter().all(|l| *l > 0.0) && a.angles.iter().all(|d| d.is_some()), "{:?} {:?}", a.lengths, a.angles);
}

/// The inspector shows X and Y on one line, and in a narrow panel one under the other, each beside its label.
#[test]
fn the_inspectors_coordinates_stand_one_under_the_other_in_a_narrow_panel() {
    let mut panel = Panel::new(app(), super::show);
    for (width, one_line) in [(super::NARROW_PANEL + 20.0, true), (super::NARROW_PANEL - 20.0, false)] {
        panel.room(egui::vec2(width, 1600.0)).frame();
        panel.frame();
        let [x, y] = ["X", "Y"].map(|name| {
            let (label, field) = (panel.rect_role(name, Role::LABEL), panel.rect_role(name, Role::SPIN_BUTTON));
            assert!(label.right() <= field.left() && label.y_range().intersects(field.y_range()), "{name} at {width}: {label:?} {field:?}");
            assert!(field.right() <= width, "{name} stays in the panel at {width}: {field:?}");
            field
        });
        assert_eq!(x.y_range().intersects(y.y_range()), one_line, "at {width}: {x:?} {y:?}");
    }
}

#[test]
fn a_short_anchor_inspector_scrolls_to_the_selected_anchors_actions() {
    let mut app = app();
    let path = app.run("path.create", json!({ "anchors": [{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}] })).unwrap();
    let id = vectorcraft_doc::NodeId(path["id"].as_u64().unwrap());
    app.session
        .select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    let mut panel = Panel::new(app, super::show);
    let room = egui::vec2(220.0, 180.0);
    panel.room(room).frame();
    panel.frame();
    let action = "Remove Points, Keep Shape";
    assert!(panel.rect(action).bottom() > room.y, "the action starts clipped");
    panel.focus(action);
    let rect = panel.rect(action);
    assert!(panel.focused(action) && rect.top() >= 0.0 && rect.bottom() <= room.y, "focus reveals the action: {rect:?}");
    panel.focus("Make Smooth");
    panel.click("Make Smooth");
    let anchor = readout(&panel.app()).anchor.unwrap();
    // test-lint: allow all-unguarded the readout always holds two handle lengths
    assert!(anchor.lengths.iter().all(|length| *length > 0.0));
}

/// The Anchor Inspector's anchor fields with what each test types: the field's name, which of the fields with that name
/// it is (each contextual name is unique) and the text typed.
const ANCHOR_TYPED: [(&str, usize, &str); 6] = [
    ("X", 0, "40"),
    ("Y", 0, "60"),
    ("Length: Incoming handle", 0, "30"),
    ("Angle: Incoming handle", 0, "45"),
    ("Length: Outgoing handle", 0, "25"),
    ("Angle: Outgoing handle", 0, "200"),
];

#[test]
fn handle_fields_have_distinct_accessible_names_and_edit_the_named_handle() {
    use crate::i18n::{Lang, LangExt};

    let previous = crate::i18n::current();
    for code in ["en", "de"] {
        for (caption, context, side, length, text, expected) in [
            ("Length", "Incoming handle", 0, true, "30", 30.0),
            ("Angle", "Incoming handle", 0, false, "45", 45.0),
            ("Length", "Outgoing handle", 1, true, "25", 25.0),
            ("Angle", "Outgoing handle", 1, false, "200", 200.0),
        ] {
            let mut app = app_with_smooth_anchor();
            app.session.prefs.interface_language = code.into();
            crate::i18n::set_current(Lang::from_code(code).unwrap());
            let mut panel = Panel::new(app, super::show);
            let name = format!("{} {}", crate::i18n::colon(crate::i18n::t(caption)), crate::i18n::t(context));
            assert!(panel.shows_role(&name, Role::SPIN_BUTTON), "the handle field has its own accessible name: {name}");
            assert_eq!(panel.painted(tl!("In")).len(), 1);
            assert_eq!(panel.painted(tl!("Out")).len(), 1);
            assert_eq!(panel.painted(tl!("Angle")).len(), 2, "the visible angle captions stay short");
            panel.focus(&name);
            assert!(panel.focused_role(&name, Role::SPIN_BUTTON), "accessible focus reaches {name}");
            panel.type_into(&name, text);
            let anchor = readout(&panel.app()).anchor.unwrap();
            let value = if length { Some(anchor.lengths[side]) } else { anchor.angles[side] };
            let matches = value.is_some_and(|value| {
                let error = if length { value - expected } else { (value - expected + 180.0).rem_euclid(360.0) - 180.0 };
                error.abs() < 1e-6
            });
            assert!(matches, "typing into {name} edits that handle: {value:?}");
        }
    }
    crate::i18n::set_current(previous);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

#[test]
fn canceling_an_anchor_field_restores_the_anchor_and_enter_is_one_undo_step() {
    for (label, nth, text) in ANCHOR_TYPED {
        for cancel in [false, true] {
            let mut panel = Panel::new(app_with_smooth_anchor(), super::show);
            let doc = panel.app().session.active().unwrap().doc.clone();
            let undo = undo_len(&panel.app());
            panel.click_role_nth(label, Role::SPIN_BUTTON, nth);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(text);
            panel.frame();
            let proposed = panel.app().session.active().unwrap().doc.clone();
            assert_ne!(proposed, doc, "{label} {nth} changes the anchor while typing");
            let shown = readout(&panel.app()).anchor.unwrap();
            panel.key(if cancel { Key::Escape } else { Key::Enter }, Modifiers::NONE);
            panel.frame();
            assert!(panel.shows(label), "{label} {nth}: the panel stays open");
            let app = panel.app();
            if cancel {
                assert_eq!(app.session.active().unwrap().doc, doc, "{label} {nth} restores the anchor on Escape");
                assert_eq!(undo_len(&app), undo, "{label} {nth}: Escape leaves no undo step");
            } else {
                // Enter applies the typed value once more, which can move a handle by a rounding error.
                let kept = readout(&app).anchor.unwrap();
                let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
                let angles = kept.angles.iter().zip(shown.angles).all(|(a, b)| a.zip(b).is_some_and(|(a, b)| near(a, b)));
                let lengths = kept.lengths.iter().zip(shown.lengths).all(|(a, b)| near(*a, b));
                assert!(near(kept.x, shown.x) && near(kept.y, shown.y) && lengths && angles, "{label} {nth}: Enter keeps the edit");
                assert_eq!(undo_len(&app), undo + 1, "{label} {nth}: the edit is one undo step");
            }
        }
    }
}

#[test]
fn canceling_points_per_segment_restores_its_value_and_enter_keeps_it() {
    for cancel in [false, true] {
        let mut panel = Panel::new(app_with_smooth_anchor(), super::show);
        let undo = undo_len(&panel.app());
        panel.click_role("Points per segment", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("5");
        panel.key(if cancel { Key::Escape } else { Key::Enter }, Modifiers::NONE);
        panel.frame();
        assert!(panel.shows("Points per segment"), "the panel stays open");
        let kept = if cancel { 1 } else { 5 };
        assert_eq!(panel.app().addon_panels.inspector.points_per_segment, kept, "canceled: {cancel}");
        assert_eq!(undo_len(&panel.app()), undo, "the field adds no undo step");
    }
}

/// A number past a field's limit names the range in the status bar, in Anchor Inspector, Parametric Shape and Parallel
/// Offset.
#[test]
fn a_number_past_its_limit_names_the_range() {
    use craft::ui::runtime::env::{Env, UnitKind};
    use craft::ui::text::TextWords;
    use vectorcraft_tools::addons::parametric_shape::{MAX_COUNT, MIN_COUNT};
    use vectorcraft_tools::addons::{parallel_offset, shared_edge};

    type Draw = fn(&mut VectorcraftApp, &mut egui::Ui);
    let whole = |panel: &Panel, low: u32, high: u32| {
        let env = Env::of_root(panel.ctx());
        let end = |n: u32| env.units().number(f64::from(n), 0..=0);
        env.words::<TextWords>().range_integer.fill(&[("low", &end(low)), ("high", &end(high))])
    };
    let (fewest, most) = parallel_offset::COUNT_RANGE;
    for (draw, field, low, high) in [
        (super::show as Draw, "Points per segment", 1, 100),
        (super::shape::show, "Count", MIN_COUNT, MAX_COUNT),
        (super::parallel_offset::show, "Copies", fewest, most),
    ] {
        let mut panel = Panel::new(app_with_smooth_anchor(), draw);
        panel.type_into(field, "100000");
        assert_eq!(panel.app().ui.status, whole(&panel, low, high), "{field}");
    }

    let mut panel = Panel::new(app_with_smooth_anchor(), super::show);
    panel.type_into("Coincidence", "-1");
    assert_eq!(panel.app().session.tool_options_of(shared_edge::ID)["tolerance"].as_f64(), Some(0.0));
    let env = Env::of_root(panel.ctx());
    let end = |n| env.units().text(UnitKind::Points, n, 3..=3);
    let expected = env.words::<TextWords>().range_value.fill(&[("low", &end(0.0)), ("high", &end(shared_edge::MAX_COINCIDENCE))]);
    assert_eq!(panel.app().ui.status, expected);
}

/// The In and Out rows label their Angle fields with a word, and every run of text the panel paints uses characters the
/// interface fonts draw without craft-fonts, so no label shows a missing-glyph box.
#[test]
fn the_anchor_inspector_paints_only_characters_the_interface_fonts_draw() {
    use craft::ui::fonts::{FontRef, Sample, missing_glyphs};
    let panel = Panel::new(app_with_smooth_anchor(), super::show);
    let stack = crate::ui_fonts::stack_without_craft_fonts();
    let texts = panel.texts();
    assert_eq!(panel.painted("Angle").len(), 2, "the In and Out rows each label their angle field: {texts:?}");
    for (text, _) in &texts {
        let missing = missing_glyphs(&stack, &FontRef::proportional(), [Sample::new("en", "Anchor Inspector", text)], false);
        assert!(missing.is_empty(), "{text:?}: {missing:?}");
    }
}

#[test]
fn double_clicking_the_brush_opens_its_options_and_ok_sets_them() {
    let mut app = app_with_window();
    let ctx = host::ctx(&app);
    let numbers = |app: &VectorcraftApp| {
        held(app, |d| {
            let f = d.expect("the held dialog").fields();
            (f.number("size"), f.number("tolerance"), f.bool("pressure"))
        })
    };
    let ok = |app: &mut VectorcraftApp, set: &[(&str, FieldValue)]| {
        held(app, |d| {
            let d = d.expect("the held dialog");
            for (key, value) in set {
                d.set_field(*key, value.clone());
            }
        });
        app.dialogs().expect("the window's dialogs").with(|h| h.confirm::<HostedParamDialog>(&ctx));
        crate::dialogs::host::pump(app, &ctx);
        // A held OK closes at the dialog's next pass.
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
    };
    app.run("tool.options", json!({"tool": "anchorEraserBrush"})).unwrap();
    assert_eq!(numbers(&app), (Some(20.0), Some(10.0), Some(false)));
    ok(&mut app, &[("size", FieldValue::Number(64.0)), ("pressure", FieldValue::Bool(true))]);
    assert!(held(&app, |d| d.is_none()), "OK closes the dialog");
    let o = app.session.tool_options_of("anchorEraserBrush");
    assert_eq!((o["size"].as_f64(), o["pressure"].as_bool()), (Some(64.0), Some(true)));
    // The Extend Path tool's mode: a value the tool refuses keeps the dialog open and the option as it was.
    app.run("tool.options", json!({"tool": "extendPath"})).unwrap();
    ok(&mut app, &[("mode", FieldValue::Text("bogus".into()))]);
    assert!(held(&app, |d| d.is_some()), "a refusal keeps the dialog open");
    assert_eq!(app.session.tool_options_of("extendPath")["mode"], json!("straight"));
    ok(&mut app, &[("mode", FieldValue::Text("arc".into()))]);
    assert_eq!(app.session.tool_options_of("extendPath")["mode"], json!("arc"));
    // The Tangent Circle tool's radius for Shift, Add Points to Existing Paths (off to start), Ask For
    // Circle Radius and Auto-Update Default.
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    let shown = held(&app, |d| {
        let f = d.expect("the held dialog").fields();
        (f.number("radius"), f.bool("addPoints"), f.bool("askRadius"), f.bool("autoUpdateDefault"))
    });
    assert_eq!(shown, (Some(36.0), Some(false), Some(false), Some(false)));
    let rows = super::options_params("tangentCircle", crate::canvas::rulers::general_lengths(&app));
    assert!(rows.iter().any(|p| p.key == "addPoints" && p.label.as_str() == "Add Points to Existing Paths"), "the option has a row");
    ok(&mut app, &[("radius", FieldValue::Number(12.5)), ("addPoints", FieldValue::Bool(true)), ("askRadius", FieldValue::Bool(true))]);
    let o = app.session.tool_options_of("tangentCircle");
    assert_eq!(
        (o["radius"].clone(), o["addPoints"].clone(), o["askRadius"].clone(), o["autoUpdateDefault"].clone()),
        (json!(12.5), json!(true), json!(true), json!(false))
    );
    assert_eq!(KIND, "pathToolOptions");
}

/// Presses OK of the open options dialog with `divisions`, as its field keeps it unchecked.
fn ok_divisions(app: &mut VectorcraftApp, divisions: i64) {
    let ctx = host::ctx(app);
    held(app, |d| d.expect("the held dialog").set_field(super::CURVE_NORMAL_DIVISIONS, FieldValue::Int(divisions)));
    app.dialogs().expect("the window's dialogs").with(|h| h.confirm::<HostedParamDialog>(&ctx));
    crate::dialogs::host::pump(app, &ctx);
    crate::tests_synthetic::key_frame(app, &ctx, vec![]);
}

/// A double-click on Measure & Inspect opens a dialog with the number of divisions alone, a measurement made with the
/// tool left out. OK stores the number, which Shift over a curve then uses, without an undo step.
#[test]
fn measure_and_inspect_options_set_the_curve_normal_divisions() {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let mut app = app_with_window();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 200, "height": 200})).unwrap();
    app.select_tool("measureInspect");
    let view = app.view_info();
    for (kind, x) in [(PointerKind::Down, 100.0), (PointerKind::Drag, 140.0), (PointerKind::Up, 140.0)] {
        app.session.pointer(&PointerEvent::new(kind, x, 150.0), view).unwrap();
    }
    assert!(app.session.tool_options_of("measureInspect")["distance"].is_number(), "the tool holds a measurement");
    let steps = undo_len(&app);

    crate::toolbar::double_click_options(&mut app, "measureInspect");
    let shown = held(&app, |d| {
        let fields = d.expect("the held dialog").fields();
        fields.iter().map(|(key, value)| (key.to_owned(), value.clone())).collect::<Vec<_>>()
    });
    assert_eq!(shown, [(super::CURVE_NORMAL_DIVISIONS.to_owned(), FieldValue::Int(20))], "the number alone");
    let rows = super::options_params("measureInspect", crate::canvas::rulers::general_lengths(&app));
    assert_eq!(rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(), ["Curve Normal Divisions"]);
    ok_divisions(&mut app, 7);
    assert!(held(&app, |d| d.is_none()), "OK closes the dialog");
    assert_eq!((app.session.prefs.measure_curve_normal_divisions, undo_len(&app)), (7, steps));

    // The middle of the ellipse's upper right quarter.
    let on_curve = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let hover = |app: &mut VectorcraftApp, shift| {
        let event = PointerEvent::new(PointerKind::Move, 150.0 + on_curve, 150.0 - on_curve).with_mods(Mods { shift, ..Mods::default() });
        app.session.pointer(&event, view).unwrap();
        lines(app)
    };
    let measurement = hover(&mut app, false);
    assert_eq!(hover(&mut app, true) - measurement, 8, "a normal at both ends and between the seven divisions");
}

/// A number past the range is never stored: the field refuses it, and an OK that carries one keeps the dialog open.
/// Cancel leaves the stored number. The dialog opens without a document too, and a stored number past the range shows as
/// the one the tool draws with.
#[test]
fn measure_and_inspect_options_keep_the_stored_number_when_refused_or_canceled() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    let ctx = host::ctx(&app);
    app.run("tool.options", json!({"tool": "measureInspect"})).unwrap();
    let id = host::dialog_id(&app);
    let typed = app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, super::CURVE_NORMAL_DIVISIONS, json!(1)));
    assert!(typed.is_err(), "the field refuses 1");
    ok_divisions(&mut app, 1);
    assert!(held(&app, |d| d.is_some()), "a refusal keeps the dialog open");
    assert_eq!(app.session.prefs.measure_curve_normal_divisions, 20);
    host::cancel(&app, id);
    host::frame(&mut app);
    assert!(held(&app, |d| d.is_none()), "Cancel closes the dialog");
    assert_eq!(app.session.prefs.measure_curve_normal_divisions, 20);

    app.session.prefs.measure_curve_normal_divisions = 5000;
    app.run("tool.options", json!({"tool": "measureInspect"})).unwrap();
    assert_eq!(held(&app, |d| d.expect("the held dialog").fields().int(super::CURVE_NORMAL_DIVISIONS)), Some(1000));
}

/// The Tangent Circle tool's options dialog has a row for each option, a fractional snapping
/// tolerance opens as it is, and every color has a label, in the tool's order.
#[test]
fn the_tangent_circle_options_have_their_rows_and_a_fractional_tolerance() {
    use craft::ui::patterns::form_dialogs::ParamKind;
    let mut app = app_with_window();
    let params = super::options_params("tangentCircle", crate::canvas::rulers::general_lengths(&app));
    let rows: Vec<(&str, &str)> = params.iter().map(|p| (p.key.as_str(), p.label.as_str())).collect();
    assert_eq!(
        rows,
        [
            ("radius", "Radius"),
            ("addPoints", "Add Points to Existing Paths"),
            ("center", "Circle Center"),
            ("radii", "Circle Radii Lines"),
            ("color", "Color"),
            ("snapTolerance", "Snap Tolerance"),
            ("snapWithoutGuides", "Snap When Smart Guides Are Off"),
            ("askRadius", "Ask For Circle Radius"),
            ("autoUpdateDefault", "Auto-Update Default"),
        ]
    );
    let colors = params.iter().find_map(|p| match &p.kind {
        ParamKind::Choice { options, .. } if p.key == "color" => {
            Some(options.iter().map(|(id, label)| (id.clone(), label.as_str().to_owned())).collect::<Vec<_>>())
        }
        _ => None,
    });
    let expected: Vec<(String, String)> = vectorcraft_tools::addons::tangent_circle::COLORS
        .iter()
        .zip(super::TANGENT_CIRCLE_COLORS)
        .map(|((name, _), label)| ((*name).to_owned(), label.to_owned()))
        .collect();
    assert_eq!(colors, Some(expected));
    for (name, _) in vectorcraft_tools::addons::tangent_circle::COLORS {
        assert!(super::TANGENT_CIRCLE_COLORS.iter().any(|label| label.to_lowercase() == *name), "{name} has a label");
    }
    app.run("tool.setOption", json!({"tool": "tangentCircle", "values": {"snapTolerance": 7.5}})).unwrap();
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    assert_eq!(held(&app, |d| d.expect("the held dialog").fields().number("snapTolerance")), Some(7.5));
}

#[test]
fn the_parametric_shape_panel_edits_the_selected_shape_or_the_tools_next_one() {
    let mut app = app();
    // Nothing selected: the tool's next shape.
    let (id, shape) = super::shape::target(&app);
    assert!(id.is_none() && shape.kind == ShapeKind::Polygon && !super::shape::plain_selected(&app));
    app.run("tool.setOption", json!({"tool": "parametricShape", "values": {"kind": "gear"}})).unwrap();
    assert!(super::shape::target(&app).1.kind == ShapeKind::Gear);
    // A shape selected: its own numbers.
    app.run("addon.pathtools.shape.create", json!({"kind": "bubble", "center": [150, 150]})).unwrap();
    let (id, shape) = super::shape::target(&app);
    assert!(id.is_some() && shape.kind == ShapeKind::Bubble && !super::shape::plain_selected(&app));
    // A plain object selected: the fallback, and Convert is on offer.
    let plain = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [plain]})).unwrap();
    let (id, _) = super::shape::target(&app);
    assert!(id.is_none() && super::shape::plain_selected(&app));
}

#[test]
fn the_corner_section_counts_the_corners_apply_would_edit_and_applies_the_tools_values() {
    let mut app = app();
    let r = app
        .run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}, {"x": 10, "y": 110}], "closed": true}))
        .unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    assert_eq!(super::corner::selected_corners(&app), 4, "a path selected whole offers all its corners");
    app.run("tool.setOption", json!({"tool": "cornerTool", "values": {"radius": 12, "kind": "chamfer"}})).unwrap();
    app.session
        .select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 1), (0, 2)].into_iter().collect());
        })
        .unwrap();
    assert_eq!(super::corner::selected_corners(&app), 2, "only the direct-selected corners");
    // What Apply runs: the tool's values on the selected corners, one undo step.
    let steps = app.session.doc().unwrap().history.undo.len();
    let options = app.session.tool_options_of("cornerTool");
    app.run("addon.pathtools.cornerSet", json!({"radius": options["radius"], "kind": options["kind"]})).unwrap();
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(app.session.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().anchor_count(), 6);
    assert_eq!(super::corner::selected_corners(&app), 2, "still selected");
}

#[test]
fn the_effect_choices_offer_the_effects_default_and_only_values_its_params_name() {
    for (effect, key) in [
        ("addon.path.addAnchors", "target"),
        ("addon.path.addAnchors", "spacing"),
        ("addon.path.extend", "startShape"),
        ("addon.path.extend", "endShape"),
        ("addon.path.close", "mode"),
        ("addon.path.retract", "handles"),
        ("addon.path.split", "anchors"),
    ] {
        let doc = vectorcraft_effects::effect_info(effect).unwrap();
        let options = vectorcraft_ui_dialogs::addons::pathtools::testing::effect_choices(effect, key).expect(key);
        let default = doc.defaults[key].as_str().unwrap();
        assert!(options.iter().any(|(_, value)| *value == default), "{effect} {key}");
        assert!(options.iter().all(|(_, value)| doc.params.contains(&format!("\"{value}\""))), "{effect} {key}");
    }
}

/// A percentage typed alone into a size field (the Corner Tool's radius, a shape's W and Corner Radius, a handle's
/// Length) is that share of the size the field shows, in a unit other than the stored points too.
#[test]
fn a_lone_percentage_in_a_size_field_is_that_share_of_the_size() {
    let mut app = app();
    app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
    app.run("tool.setOption", json!({"tool": "cornerTool", "values": {"radius": 12}})).unwrap();
    app.run("tool.setOption", json!({"tool": "parametricShape", "values": {"radius": 10}})).unwrap();
    let r = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}], "closed": false})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    app.session
        .select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    app.run("addon.pathtools.smooth", json!({})).unwrap();
    let shape = super::shape::target(&app).1;
    let length = readout(&app).anchor.unwrap().lengths[0];
    let halved = |before: f64, after: f64| (after - before / 2.0).abs() < 1e-6;

    // The three panels, each in its own id scope, as their docked panels are.
    let mut panel = Panel::new(app, |app, ui| {
        ui.push_id("corner", |ui| super::corner::section(app, ui));
        ui.push_id("shape", |ui| super::shape::show(app, ui));
        ui.push_id("inspector", |ui| super::show(app, ui));
    });
    for field in ["Radius", "W", "Corner Radius", "Length: Incoming handle"] {
        panel.type_into(field, "50%");
    }
    let app = panel.app();
    let radius = app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap();
    assert!(halved(12.0, radius), "the Corner Tool's radius is {radius}");
    let typed = super::shape::target(&app).1;
    assert!(halved(shape.width, typed.width), "W went from {} to {}", shape.width, typed.width);
    assert!(halved(shape.radius, typed.radius), "Corner Radius went from {} to {}", shape.radius, typed.radius);
    let typed = readout(&app).anchor.unwrap().lengths[0];
    assert!(halved(length, typed), "the handle's Length went from {length} to {typed}");
}

/// Preferences › Units › Numbers Without Units Are Points reaches a panel's length field as it does a command
/// dialog's: in a document in picas, `12` typed alone into the Corner Tool's Radius is 12 points while it is on and
/// 12 picas while it is off.
#[test]
fn a_bare_number_in_a_panels_picas_field_follows_numbers_without_units_are_points() {
    let radius_typed = |on: bool| {
        let mut app = app();
        app.run("document.setUnits", json!({"units": "Picas"})).unwrap();
        app.run("prefs.set", json!({"key": "numbersWithoutUnitsArePoints", "value": on})).unwrap();
        let mut panel = Panel::new(app, super::corner::section);
        panel.type_into("Radius", "12");
        let app = panel.app();
        app.session.tool_options_of("cornerTool")["radius"].as_f64().unwrap()
    };
    let (points, picas) = (radius_typed(true), radius_typed(false));
    assert!((points - 12.0).abs() < 1e-6, "on: {points} pt");
    assert!((picas - 144.0).abs() < 1e-6, "off: {picas} pt");
}
