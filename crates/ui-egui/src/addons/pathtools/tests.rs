use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_tools::addons::parametric_shape::ShapeKind;

use super::{ID, KIND, readout};
use crate::addons::dialogs::tests as host;
use crate::panel_docking::PANEL_MIN_WIDTH;
use crate::tests::panel_harness::{Panel, Place, floated};
use crate::{VectorcraftApp, menus};

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app
}

/// An app with a window, which the dialogs open in.
fn app_with_window() -> VectorcraftApp {
    crate::testing::windowed(app())
}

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
    let room = egui::vec2(220.0, 215.0);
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

/// In a wide panel as in a narrow one, the full-width buttons end inside the panel, at the edge the fields above them end at.
#[test]
fn the_anchor_inspectors_buttons_end_at_the_panels_edge() {
    let mut panel = Panel::new(app_with_smooth_anchor(), super::show);
    for width in [PANEL_MIN_WIDTH, 2.0 * PANEL_MIN_WIDTH, 3.0 * PANEL_MIN_WIDTH] {
        panel.room(egui::vec2(width, 1600.0)).frame();
        panel.frame();
        let field = panel.rect("Angle: Outgoing handle");
        for name in ["Make Smooth", "Remove Points, Keep Shape", "Apply to Selected Anchors", "Set Corners…"] {
            let button = panel.rect(name);
            assert!(button.left() >= -0.5 && button.right() <= width + 0.5, "{name} is inside the {width} pt panel: {button:?}");
            assert!((button.right() - field.right()).abs() <= 0.5, "{name} ends where the fields end at {width} pt: {button:?}, {field:?}");
        }
    }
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

/// An app whose open path's middle anchor is direct-selected and has both handles, from Make Smooth.
fn app_with_smooth_anchor() -> VectorcraftApp {
    let mut app = app();
    let r = app.run("path.create", json!({"anchors": [{"x": 10, "y": 10}, {"x": 110, "y": 10}, {"x": 110, "y": 110}], "closed": false})).unwrap();
    let id = vectorcraft_doc::NodeId(r["id"].as_u64().unwrap());
    app.session
        .select(|_, sel| {
            sel.set([id]);
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    app.run("addon.pathtools.smooth", json!({})).unwrap();
    app
}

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

/// In German at the narrowest panel width, each Close Path button shows its whole label: a button the line has no
/// room for goes to the next line instead of being cut short.
#[test]
fn the_close_path_buttons_keep_their_labels_in_a_narrow_panel_in_german() {
    let names = ["Keep Handles", "Straight", "Smooth"];
    let wide = floated(app_with_smooth_anchor(), ID, "de", Place::Floating(600.0), &names);
    let cut = floated(app_with_smooth_anchor(), ID, "de", Place::Floating(PANEL_MIN_WIDTH), &names).cut_off(&wide, &names);
    assert!(cut.is_empty(), "cut off: {cut:?}");
}

/// Runs `f` on the held options dialog, `None` when none is open.
fn held<R>(app: &VectorcraftApp, f: impl FnOnce(Option<&mut HostedParamDialog>) -> R) -> R {
    app.dialogs().expect("the window's dialogs").with(|h| f(h.get_mut::<HostedParamDialog>()))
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

/// The straight lines the active tool draws over the canvas: Measure & Inspect's normals, and its last measurement's.
fn lines(app: &mut VectorcraftApp) -> usize {
    let view = app.view_info();
    let overlays = app.session.overlays(view);
    overlays.iter().filter(|overlay| matches!(overlay, vectorcraft_tools::Overlay::Line { .. })).count()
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

/// Shift and Alt show and hide the normals of the curve under a resting pointer as they are pressed and let go, with the
/// older setting for them off, and a lone Alt leaves the menu bar without the keys on Windows.
#[test]
fn shift_and_alt_show_the_normals_under_a_resting_pointer() {
    use egui::Event::ModifiersChanged;
    let mut app = app();
    app.run("shape.ellipse", json!({"x": 50, "y": 50, "width": 200, "height": 200})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.session.prefs.alt_selects_menu_bar = true;
    app.session.prefs.measure_curve_normals = false;
    app.session.prefs.measure_curve_normal_divisions = 4;
    app.select_tool("measureInspect");
    let ctx = crate::testing::ui_context();
    craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Windows);
    let mut time = 0.0;
    // A second apart, so the view has come to rest before each frame reads what is under the pointer.
    let mut frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        time += 1.0;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let raw = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        crate::testing::app_frame(app, &ctx, raw);
    };
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    let on_curve = 100.0 * std::f64::consts::FRAC_1_SQRT_2;
    let at = app.canvas_view().unwrap().affine() * craft_geom::Point::new(150.0 + on_curve, 150.0 - on_curve);
    frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(at.x as f32, at.y as f32))]);
    frame(&mut app, vec![]);
    assert_eq!(lines(&mut app), 0, "no key held");
    for (held, normals) in [(Modifiers::SHIFT, 5), (Modifiers::ALT, 1), (Modifiers::SHIFT | Modifiers::ALT, 6)] {
        frame(&mut app, vec![ModifiersChanged(held)]);
        assert_eq!(lines(&mut app), normals, "{held:?} pressed");
        frame(&mut app, vec![ModifiersChanged(Modifiers::NONE)]);
        assert_eq!(lines(&mut app), 0, "{held:?} let go");
    }
    frame(&mut app, vec![]);
    assert!(!craft::ui::menu::bar::is_focused(&ctx), "the canvas keeps the keys after a lone Alt");
}

/// The Tangent Circle tool's options dialog shows the preview and snapping options, OK sets them,
/// and a value the tool refuses sets none of them and keeps the dialog open.
#[test]
fn the_tangent_circle_options_set_the_preview_and_snapping() {
    let mut app = app_with_window();
    let ctx = host::ctx(&app);
    let ok = |app: &mut VectorcraftApp, set: &[(&str, FieldValue)]| {
        held(app, |d| {
            let d = d.expect("the held dialog");
            for (key, value) in set {
                d.set_field(*key, value.clone());
            }
        });
        app.dialogs().expect("the window's dialogs").with(|h| h.confirm::<HostedParamDialog>(&ctx));
        crate::dialogs::host::pump(app, &ctx);
        crate::tests_synthetic::key_frame(app, &ctx, vec![]);
    };
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    let shown = held(&app, |d| {
        let f = d.expect("the held dialog").fields();
        (f.bool("center"), f.bool("radii"), f.text("color").map(str::to_owned), f.number("snapTolerance"), f.bool("snapWithoutGuides"))
    });
    assert_eq!(shown, (Some(true), Some(true), Some("red".to_owned()), Some(3.0), Some(true)));
    ok(
        &mut app,
        &[
            ("center", FieldValue::Bool(false)),
            ("radii", FieldValue::Bool(false)),
            ("color", FieldValue::Text("magenta".into())),
            ("snapTolerance", FieldValue::Number(9.0)),
            ("snapWithoutGuides", FieldValue::Bool(false)),
        ],
    );
    assert!(held(&app, |d| d.is_none()), "OK closes the dialog");
    let o = app.session.tool_options_of("tangentCircle");
    assert_eq!((&o["center"], &o["radii"], &o["color"], &o["snapWithoutGuides"]), (&json!(false), &json!(false), &json!("magenta"), &json!(false)));
    assert_eq!(o["snapTolerance"].as_f64(), Some(9.0));
    // A negative tolerance is refused: nothing changes and the dialog stays open.
    app.run("tool.options", json!({"tool": "tangentCircle"})).unwrap();
    ok(&mut app, &[("center", FieldValue::Bool(true)), ("snapTolerance", FieldValue::Number(-2.0))]);
    assert!(held(&app, |d| d.is_some()), "a refusal keeps the dialog open");
    let o = app.session.tool_options_of("tangentCircle");
    assert_eq!((&o["center"], o["snapTolerance"].as_f64()), (&json!(false), Some(9.0)));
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

/// The panel's W and H use the shared reference index in the box's stored orientation,
/// including for shapes created with a rotated outline.
#[test]
fn the_parametric_shape_panels_size_fields_keep_the_shared_reference_point() {
    for (refi, rotation) in [(0usize, 0.0), (8, 0.0), (2, 30.0), (0, 180.0)] {
        let mut app = app();
        let params = json!({"kind": "rectangle", "center": [150, 150], "width": 100, "height": 60, "rotation": rotation});
        let id = vectorcraft_doc::NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
        let shape =
            |app: &VectorcraftApp| vectorcraft_tools::addons::parametric_shape::read(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
        app.ui.transform_panel.reference_point = refi;
        let (before, was) = (shape(&app), app.selection_box().unwrap().reference_point(refi));
        let mut panel = Panel::new(app, super::shape::show);
        panel.type_into("W", "160");
        panel.type_into("H", "20");
        let mut app = panel.app();
        let after = shape(&app);
        assert!(after.width > before.width && after.height < before.height, "reference {refi}: W and H took {after:?}");
        let moved = app.selection_box().unwrap().reference_point(refi).distance(was);
        assert!(moved < 1e-6, "reference {refi}, rotation {rotation}: the reference point moved {moved} pt");
    }
    // With an anchor direct-selected the locator shows the anchors' box, so W keeps the shape's center.
    let mut app = app();
    let params = json!({"kind": "rectangle", "center": [150, 150], "width": 100, "height": 60});
    let id = vectorcraft_doc::NodeId(app.run("addon.pathtools.shape.create", params).unwrap()["id"].as_u64().unwrap());
    app.session
        .select(|_, sel| {
            sel.anchors.insert(id, [(0, 1)].into_iter().collect());
        })
        .unwrap();
    app.ui.transform_panel.reference_point = 0;
    let mut panel = Panel::new(app, super::shape::show);
    panel.type_into("W", "160");
    let app = panel.app();
    let after = vectorcraft_tools::addons::parametric_shape::read(app.session.active().unwrap().doc.node(id).unwrap()).unwrap();
    assert!((after.width - 160.0).abs() < 1e-6 && after.center.distance(craft_geom::Point::new(150.0, 150.0)) < 1e-6, "{after:?}");
}

/// The Corner Tool and Shared Edge Merge Tool items leave a floating Anchor Inspector showing
/// instead of closing it, and in Presentation Mode they choose the tool without failing.
#[test]
fn the_tool_items_keep_a_floating_anchor_inspector_showing() {
    let mut app = app();
    app.run("window.panel.float", json!({ "panel": ID })).unwrap();
    assert!(crate::panel_docking::visible(&app, ID));
    for command in [super::corner::COMMAND, super::shared_edge::COMMAND] {
        app.run(command, json!({})).unwrap();
        assert!(crate::panel_docking::visible(&app, ID), "{command} leaves the panel showing");
    }
    app.ui.screen_mode = 3;
    app.run(super::corner::COMMAND, json!({})).unwrap();
    assert_eq!(app.session.tool_id(), "cornerTool");
    app.ui.screen_mode = 0;
    assert!(crate::panel_docking::visible(&app, ID), "the panel shows when Presentation Mode ends");
}

/// A double-click on the Corner, Shared Edge Merge, Parametric Shape or Smart Pen tool
/// (`tool.options`) shows the panel that holds the tool's options.
#[test]
fn the_tools_with_panel_options_show_their_panel() {
    for (tool, panel) in [("cornerTool", ID), ("sharedEdge", ID), ("parametricShape", super::shape::ID), ("smartPen", crate::addons::pen::ID)] {
        let mut app = app();
        assert!(!crate::panel_docking::visible(&app, panel), "{panel} starts hidden");
        app.run("tool.options", json!({ "tool": tool })).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(crate::panel_docking::visible(&app, panel), "{tool} shows {panel}");
    }
    let err = app().run("tool.options", json!({"tool": "slideAnchor"})).unwrap_err();
    assert_eq!(err, "the slideAnchor tool has no options");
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
        let options = super::effect_choices(effect, key).expect(key);
        let default = doc.defaults[key].as_str().unwrap();
        assert!(options.iter().any(|(_, value)| *value == default), "{effect} {key}");
        assert!(options.iter().all(|(_, value)| doc.params.contains(&format!("\"{value}\""))), "{effect} {key}");
    }
}

/// Common Tangents… on a point and an ellipse: every Tangents choice previews the same two lines
/// from the point, OK keeps them as one step, and a point inside the ellipse changes nothing and
/// says why.
#[test]
fn common_tangents_on_a_point_gives_the_same_lines_for_every_choice() {
    let mut app = app_with_window();
    let oval = app.run("shape.ellipse", json!({"x": 180.0, "y": 120.0, "width": 80.0, "height": 60.0})).unwrap()["id"].as_u64().unwrap();
    let point =
        |app: &mut VectorcraftApp, x: f64, y: f64| app.run("path.create", json!({"anchors": [{"x": x, "y": y}]})).unwrap()["id"].as_u64().unwrap();
    let dot = point(&mut app, 40.0, 150.0);
    app.run("select.set", json!({"ids": [oval, dot]})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node_count();
    // The end points of every two-anchor path in the document, rounded and sorted.
    let lines = |app: &VectorcraftApp| {
        let mut ends = Vec::new();
        app.session.doc().unwrap().doc.walk(|node| {
            if let Some(path) = node.path_data() {
                for sub in &path.subpaths {
                    if sub.anchors.len() == 2 {
                        let mut pair: Vec<(i64, i64)> =
                            sub.anchors.iter().map(|a| ((a.p.x * 1e6).round() as i64, (a.p.y * 1e6).round() as i64)).collect();
                        pair.sort();
                        ends.push(pair);
                    }
                }
            }
        });
        ends.sort();
        ends
    };
    let (start, n, nodes) = (app.session.doc().unwrap().doc.clone(), steps(&app), count(&app));
    let open = |app: &mut VectorcraftApp| {
        host::open_item(app, "Path Precision Tools", "Common Tangents…");
        host::dialog_id(app)
    };

    // Each choice previews the same two lines, and OK with that choice keeps them as one step;
    // undo puts the document back as it was.
    let mut first: Option<Vec<Vec<(i64, i64)>>> = None;
    for (_, kind) in super::TANGENT_KINDS {
        let id = open(&mut app);
        host::set(&app, id, "preview", json!(true));
        host::set(&app, id, "tangents", json!(kind));
        host::frame(&mut app);
        assert_eq!(count(&app), nodes + 2, "{kind}: the two lines from the point");
        let previewed = lines(&app);
        assert_eq!(previewed.len(), 2, "{kind}");
        let first = first.get_or_insert_with(|| previewed.clone());
        assert_eq!(&previewed, first, "{kind}: the same lines as the first choice");
        assert!(host::confirm(&app, id), "{kind}: OK is enabled");
        host::frame(&mut app);
        assert_eq!((steps(&app), count(&app)), (n + 1, nodes + 2), "{kind}: one undo step");
        assert_eq!(&lines(&app), first, "{kind}: OK keeps the previewed lines");
        app.run("edit.undo", json!({})).unwrap();
        app.run("select.set", json!({"ids": [oval, dot]})).unwrap();
        assert_eq!((steps(&app), count(&app)), (n, nodes), "{kind}: undone");
        assert_eq!(app.session.doc().unwrap().doc, start, "{kind}: undo restores the document");
    }
    let first = first.unwrap();

    // Switching the choice while the preview is on keeps the same two lines on the canvas.
    let id = open(&mut app);
    host::set(&app, id, "preview", json!(true));
    host::frame(&mut app);
    for (_, kind) in super::TANGENT_KINDS.iter().rev() {
        host::set(&app, id, "tangents", json!(kind));
        host::frame(&mut app);
        assert_eq!(count(&app), nodes + 2, "{kind}: switched in place");
        assert_eq!(lines(&app), first, "{kind}: the same lines after the switch");
    }
    host::cancel(&app, id);
    host::frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, start, "Cancel takes the preview away");
    assert_eq!(steps(&app), n, "and adds no undo step");

    // A point inside the ellipse: nothing changes, and a message says why.
    let inside = point(&mut app, 220.0, 150.0);
    app.run("select.set", json!({"ids": [oval, inside]})).unwrap();
    let (n, nodes) = (steps(&app), count(&app));
    let id = open(&mut app);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert_eq!((steps(&app), count(&app)), (n, nodes));
    assert!(app.ui.status.contains("The point lies inside the path"), "{}", app.ui.status);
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

#[test]
fn add_inscribed_circle_draws_its_circles_without_a_dialog() {
    let mut app = app_with_window();
    let find = |app: &VectorcraftApp| {
        let entries = menus::menu_entries(app);
        entries
            .into_iter()
            .find(|e| e.path == ["Object", "Plug-ins", "Path Precision Tools"] && e.label == "Add Inscribed Circle")
            .expect("Add Inscribed Circle")
    };
    let item = find(&app);
    assert_eq!((item.command.as_deref(), &item.params), (Some(super::INSCRIBED_CIRCLE), &json!({})));
    assert!(!item.enabled, "with nothing selected");
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 100, "y": 20, "width": 20, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    let (steps, nodes) = (app.session.doc().unwrap().history.undo.len(), app.session.doc().unwrap().doc.node_count());
    let item = find(&app);
    assert!(item.enabled);
    let (cmd, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(&mut app, &cmd, p);
    assert!(held(&app, |d| d.is_none()), "no dialog opens");
    let st = app.session.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.doc.node_count()), (steps + 1, nodes + 2), "a circle in each rectangle, one undo step");
    let made = &st.selection.objects;
    assert_eq!(made.len(), 2, "the two circles are selected: {made:?}");
    for (id, inside) in made.iter().zip([[10.0, 20.0, 40.0, 60.0], [100.0, 20.0, 120.0, 60.0]]) {
        assert!(id.0 != a && id.0 != b, "{id:?} is a new object");
        let live = match &st.doc.node(*id).unwrap().kind {
            vectorcraft_doc::NodeKind::Path { live, .. } => live.as_deref(),
            _ => None,
        };
        assert!(matches!(live, Some(vectorcraft_doc::LiveShape::Ellipse { w, h, .. }) if w == h), "{id:?} is a live circle");
        let r = st.doc.bounds_of(&[*id], false).unwrap();
        assert!(r.x0 >= inside[0] && r.y0 >= inside[1] && r.x1 <= inside[2] && r.y1 <= inside[3], "{r:?} inside {inside:?}");
    }
}
