//! The shape fields of the Control bar with the Selection tool, and an unfinished value in any of the shape fields.

use craft::behavior::Mixed;
use craft::ui::contract::Role;
use craft_geom::shapes::EllipseMode;
use egui::{Event, Key, Modifiers, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_tools::addons::box3d::CustomShape;
use vectorcraft_ui_egui::VectorcraftApp;
use vectorcraft_ui_egui::toolbar::control_bar_options;

use crate::tests::panel_harness::Panel;

/// A document with the shapes `make` draws, their ids, and the Selection tool active.
fn drawn<const N: usize>(make: [(&str, Value); N]) -> (VectorcraftApp, [u64; N]) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let ids = make.map(|(command, params)| app.run(command, params).unwrap()["id"].as_u64().unwrap());
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    (app, ids)
}

fn bar(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::new(app, control_bar_options);
    panel.room(vec2(2200.0, 200.0));
    panel.frame();
    panel
}

fn number(panel: &Panel, name: &str) -> Option<f64> {
    panel.numeric_role(name, Role::SPIN_BUTTON).and_then(|n| n.value)
}

fn text(panel: &Panel, name: &str) -> Option<String> {
    panel.value_role(name, Role::SPIN_BUTTON)
}

fn select(panel: &mut Panel, ids: &[u64]) {
    panel.app().run("select.set", json!({ "ids": ids })).unwrap();
    panel.frame();
}

/// Types `value` over the number field `name` and accepts it.
fn enter(panel: &mut Panel, name: &str, value: &str) {
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(value);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
}

fn shape(panel: &Panel, id: u64) -> CustomShape {
    CustomShape::read(panel.app().session.active().unwrap().doc.node(NodeId(id)).unwrap()).unwrap()
}

fn sides(panel: &Panel, id: u64) -> u32 {
    let CustomShape::Polygon { sides, .. } = shape(panel, id) else { panic!("{id} is no polygon or star") };
    sides
}

fn steps(panel: &Panel) -> usize {
    panel.app().session.active().unwrap().history.undo.len()
}

fn star(cx: f64, points: u32) -> (&'static str, Value) {
    ("shape.star", json!({"cx": cx, "cy": 100, "radius1": 50, "radius2": 25, "points": points}))
}

fn rectangle(x: f64, radii: [f64; 4]) -> (&'static str, Value) {
    ("addon.shapes.rectangle", json!({"x": x, "y": 200, "width": 100, "height": 80, "radii": radii}))
}

fn arc(panel: &Panel, id: u64) -> ((f64, f64), EllipseMode) {
    let CustomShape::Ellipse { pie, arc_mode, .. } = shape(panel, id) else { panic!("{id} is no ellipse") };
    (pie, arc_mode)
}

/// Stars show their own fields. A count they do not share is blank, one typed there sets them all in one undo step, and
/// the Star tool keeps its options.
#[test]
fn selected_stars_show_and_take_their_own_values() {
    let (app, [five, seven]) = drawn([star(100.0, 5), star(300.0, 7)]);
    let tool = app.session.tool_options_of("star");
    let mut panel = bar(app);
    select(&mut panel, &[seven]);
    assert_eq!(number(&panel, "Points"), Some(7.0));
    assert_eq!(number(&panel, "Ratio"), Some(0.5));
    select(&mut panel, &[five, seven]);
    assert_eq!(number(&panel, "Points"), None, "the stars differ in their points");
    assert_eq!(number(&panel, "Ratio"), Some(0.5), "the stars share their ratio");
    let before = steps(&panel);
    enter(&mut panel, "Points", "2");
    assert_eq!([sides(&panel, five), sides(&panel, seven)], [2, 2]);
    assert_eq!(steps(&panel), before + 1, "one undo step for both stars");
    assert_eq!(number(&panel, "Points"), Some(2.0));
    assert_eq!(panel.app().session.tool_options_of("star"), tool, "the Star tool keeps its options");
    enter(&mut panel, "Points", "2");
    assert_eq!(steps(&panel), before + 1, "the same value again records no step");
}

/// Escape during a scrub puts the shape back and records no undo step.
#[test]
fn a_canceled_scrub_leaves_the_selected_shape_as_it_was() {
    let (app, [id]) = drawn([star(100.0, 5)]);
    let mut panel = bar(app);
    select(&mut panel, &[id]);
    let before = steps(&panel);
    panel.drag_hold_role("Points", Role::LABEL, vec2(30.0, 0.0));
    assert_ne!(sides(&panel, id), 5, "the scrub previews the count");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.release();
    assert_eq!((sides(&panel, id), steps(&panel)), (5, before));
}

/// A count typed over a shape's and then cleared puts the shape and the tool's option back at Enter, with the Selection
/// tool and with a shape tool, and leaves no preview open and no undo step.
#[test]
fn a_shape_field_left_blank_puts_the_shape_back() {
    for tool in ["selection", "star"] {
        let (mut app, [id]) = drawn([star(100.0, 5)]);
        app.run("tool.select", json!({ "tool": tool })).unwrap();
        let mut panel = bar(app);
        select(&mut panel, &[id]);
        let (before, options) = (steps(&panel), panel.app().session.tool_options_of("star"));
        panel.click_role("Points", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        assert_eq!(sides(&panel, id), 7, "{tool}: the typed count shows at once");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.key(Key::Backspace, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!((sides(&panel, id), steps(&panel)), (5, before), "{tool}");
        assert!(panel.app().session.active().unwrap().interaction.is_none(), "{tool}: no preview is left open");
        assert_eq!(panel.app().session.tool_options_of("star"), options, "{tool}: the tool's options");
    }
}

/// A count of the Star tool set outside the field during an edit stays when the emptied field is left with Enter or
/// Escape. It can come before the field is emptied, after it, or both, and it can equal the typed count, which is then the
/// count set outside the field.
#[test]
fn an_emptied_shape_field_keeps_a_count_set_outside_it() {
    let sets = [(Some(9), None), (Some(7), None), (None, Some(7)), (Some(9), Some(7)), (Some(7), Some(7))];
    for ((early, late), end) in sets.into_iter().flat_map(|counts| [(counts, Key::Enter), (counts, Key::Escape)]) {
        let case = format!("{early:?} before and {late:?} after the field is emptied, {end:?}");
        let (mut app, []) = drawn([]);
        app.run("tool.select", json!({"tool": "star"})).unwrap();
        let mut panel = bar(app);
        let options = |panel: &Panel| panel.app().session.tool_options_of("star");
        let opening = options(&panel);
        // Sets both counts of the tool, as the field does → its options then.
        let set_outside = |panel: &mut Panel, count: i32| {
            for key in ["sides", "points"] {
                panel.app().run("tool.setOption", json!({ "key": key, "value": count })).unwrap();
            }
            panel.frame();
            let set = options(panel);
            assert_eq!((&set["sides"], &set["points"]), (&json!(count), &json!(count)), "{case}");
            set
        };
        panel.click_role("Points", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        assert_eq!(options(&panel)["points"], 7, "{case}: the tool takes the typed count");
        let emptied = early.map_or(opening, |count| set_outside(&mut panel, count));
        panel.key(Key::A, Modifiers::COMMAND);
        panel.key(Key::Backspace, Modifiers::NONE);
        assert_eq!(options(&panel), emptied, "{case}: only the typed count goes when the field is emptied");
        let left = late.map_or(emptied, |count| set_outside(&mut panel, count));
        panel.key(end, Modifiers::NONE);
        panel.frame();
        assert_eq!(options(&panel), left, "{case}: the options stay as they were set");
    }
}

/// The old field's cancellation leaves a preview started for the new selection running.
#[test]
fn a_shape_field_target_change_keeps_another_gestures_preview() {
    let (app, [a, b]) = drawn([star(100.0, 5), star(300.0, 7)]);
    let mut panel = bar(app);
    select(&mut panel, &[a]);
    panel.drag_hold_role("Points", Role::LABEL, vec2(30.0, 0.0));
    assert_ne!(sides(&panel, a), 5);
    let previewed = {
        let mut app = panel.app();
        app.session.cancel_interaction().unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.session.begin_interaction("Canvas move").unwrap();
        app.session.preview("object.move", &json!({"dx": 20, "dy": 0})).unwrap();
        app.session.active().unwrap().doc.clone()
    };
    panel.frame();
    let app = panel.app();
    let st = app.session.active().unwrap();
    assert_eq!(st.interaction.as_ref().map(|it| it.label.as_str()), Some("Canvas move"));
    assert_eq!(st.doc, previewed);
}

/// The bar shows no shape fields when the selected objects are of different kinds, or one of them is no live shape.
#[test]
fn other_selections_show_no_shape_fields() {
    let path = ("path.create", json!({"d": "M 400 20 L 480 20 L 440 90 Z"}));
    let (app, [star, rectangle, path]) = drawn([star(100.0, 5), rectangle(20.0, [4.0; 4]), path]);
    let mut panel = bar(app);
    select(&mut panel, &[star]);
    assert!(panel.shows_role("Points", Role::SPIN_BUTTON));
    for ids in [&[][..], &[path], &[star, rectangle], &[star, path]] {
        select(&mut panel, ids);
        for name in ["Points", "Radius", "Start"] {
            assert!(!panel.shows_role(name, Role::SPIN_BUTTON), "{name} {ids:?}");
        }
    }
}

/// An angle cuts a whole ellipse when it leaves a gap. A mixed selection keeps each shape's own arc settings.
#[test]
fn an_angle_cuts_a_whole_ellipse() {
    let ellipse = |x: f64| ("addon.shapes.ellipse", json!({"x": x, "y": 20, "width": 100, "height": 60}));
    let (app, [a, b]) = drawn([ellipse(20.0), ellipse(200.0)]);
    let mut panel = bar(app);
    select(&mut panel, &[a]);
    let before = steps(&panel);
    enter(&mut panel, "Start", "360");
    enter(&mut panel, "End", "720");
    assert_eq!(arc(&panel, a), ((0.0, 360.0), EllipseMode::Whole));
    assert_eq!(steps(&panel), before);
    enter(&mut panel, "Start", "40");
    assert_eq!(arc(&panel, a), ((40.0, 360.0), EllipseMode::Slice));
    select(&mut panel, &[a, b]);
    assert!(panel.enabled_role("Start", Role::SPIN_BUTTON));
    assert!(panel.enabled_role("End", Role::SPIN_BUTTON));
    enter(&mut panel, "End", "720");
    assert_eq!(arc(&panel, a), ((40.0, 0.0), EllipseMode::Slice));
    assert_eq!(arc(&panel, b), ((0.0, 360.0), EllipseMode::Whole));
    assert_eq!(steps(&panel), before + 2);
}

#[test]
fn whole_shapes_with_mixed_end_angles_cut_independently() {
    let ellipse = |x: f64| ("addon.shapes.ellipse", json!({"x": x, "y": 20, "width": 100, "height": 60}));
    let (mut app, [a, b]) = drawn([ellipse(20.0), ellipse(200.0)]);
    for (id, end) in [(a, 90), (b, 180)] {
        app.run("addon.shapes.configure", json!({"ids": [id], "endAngle": end})).unwrap();
    }
    let mut panel = bar(app);
    select(&mut panel, &[a, b]);
    assert_eq!(number(&panel, "End"), None);
    let before = steps(&panel);
    enter(&mut panel, "Start", "90");
    assert_eq!(arc(&panel, a), ((0.0, 90.0), EllipseMode::Whole));
    assert_eq!(arc(&panel, b), ((90.0, 180.0), EllipseMode::Slice));
    assert_eq!(steps(&panel), before + 1);
}

#[test]
fn a_mode_change_keeps_the_slices_angles_and_undoes_both_shapes() {
    let whole = ("addon.shapes.ellipse", json!({"x": 20, "y": 20, "width": 100, "height": 60}));
    let slice = ("addon.shapes.ellipse", json!({"x": 200, "y": 20, "width": 100, "height": 60, "startAngle": 40, "endAngle": 120, "arcMode": "pie"}));
    let (app, ids @ [a, b]) = drawn([whole, slice]);
    let mut panel = bar(app);
    select(&mut panel, &ids);
    let before = steps(&panel);
    let opening = [arc(&panel, a), arc(&panel, b)];
    panel.click_role("Closed", Role::RADIO_BUTTON);
    panel.frame();
    assert_eq!(arc(&panel, a), ((0.0, 270.0), EllipseMode::Chord));
    assert_eq!(arc(&panel, b), (opening[1].0, EllipseMode::Chord));
    assert_eq!(steps(&panel), before + 1);

    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!([arc(&panel, a), arc(&panel, b)], opening);
}

/// Chooses `tool`; the 3D Box tool, which keeps the arc options, is set to draw ellipses.
fn choose_for_ellipses(app: &mut VectorcraftApp, tool: &str) {
    app.run("tool.select", json!({ "tool": tool })).unwrap();
    if tool == "box3d" {
        app.run("tool.setOption", json!({"key": "shape", "value": "ellipse"})).unwrap();
    }
}

/// Open and then Slice puts each selected shape's own cut back, with the Selection tool and with a shape tool, whose
/// options keep the angles the fields show.
#[test]
fn open_and_slice_again_keeps_each_shapes_cut() {
    let slice = |x: f64, start: f64, end: f64| {
        let params = json!({"x": x, "y": 20, "width": 100, "height": 60, "startAngle": start, "endAngle": end, "arcMode": "pie"});
        ("addon.shapes.ellipse", params)
    };
    for tool in ["selection", "ellipse", "box3d"] {
        let (mut app, ids @ [a, b]) = drawn([slice(20.0, 30.0, 200.0), slice(200.0, 40.0, 120.0)]);
        choose_for_ellipses(&mut app, tool);
        let mut panel = bar(app);
        select(&mut panel, &ids);
        let before = steps(&panel);
        for (name, mode) in [("Open", EllipseMode::Whole), ("Slice", EllipseMode::Slice)] {
            panel.click_role(name, Role::RADIO_BUTTON);
            panel.frame();
            assert_eq!(arc(&panel, a), ((30.0, 200.0), mode), "{tool}: {name}");
            assert_eq!(arc(&panel, b), ((40.0, 120.0), mode), "{tool}: {name}");
        }
        assert_eq!(steps(&panel), before + 2, "{tool}");
        if tool == "box3d" {
            let options = panel.app().session.tool_options();
            assert_eq!((&options["arcStart"], &options["arcEnd"], &options["arcMode"]), (&json!(30.0), &json!(200.0), &json!("pie")));
        }
    }
}

/// The tool's options keep the angles of a cut through Open when nothing is selected, and a tool that never cut starts
/// with the first cut.
#[test]
fn open_and_slice_again_keeps_the_tools_cut() {
    for (angles, opened, sliced) in [((30.0, 200.0), (30.0, 200.0), (30.0, 200.0)), ((40.0, 40.0), (0.0, 0.0), (0.0, 270.0))] {
        let (mut app, []) = drawn([]);
        choose_for_ellipses(&mut app, "box3d");
        for (key, value) in [("arcStart", json!(angles.0)), ("arcEnd", json!(angles.1)), ("arcMode", json!("pie"))] {
            app.run("tool.setOption", json!({ "key": key, "value": value })).unwrap();
        }
        let mut panel = bar(app);
        for (name, mode, (start, end)) in [("Open", "whole", opened), ("Slice", "pie", sliced)] {
            panel.click_role(name, Role::RADIO_BUTTON);
            panel.frame();
            let options = panel.app().session.tool_options();
            assert_eq!((&options["arcStart"], &options["arcEnd"], &options["arcMode"]), (&json!(start), &json!(end), &json!(mode)), "{name}");
        }
    }
}

#[test]
fn editing_a_slice_with_its_tool_sets_the_mode_for_future_shapes() {
    let (mut app, [id]) = drawn([("addon.shapes.ellipse", json!({"x": 20, "y": 20, "width": 100, "height": 60, "endAngle": 90, "arcMode": "pie"}))]);
    choose_for_ellipses(&mut app, "box3d");
    assert_eq!(app.session.tool_options()["arcMode"], "whole");
    let mut panel = bar(app);
    select(&mut panel, &[id]);
    enter(&mut panel, "End", "135");
    assert_eq!(arc(&panel, id), ((0.0, 135.0), EllipseMode::Slice));
    let tool = panel.app().session.tool_options();
    assert_eq!(tool["arcMode"], "pie");
    assert_eq!(tool["arcEnd"].as_f64(), Some(135.0));
}

/// Returning a Start scrub to its opening angle leaves the ellipse and the tool's arc mode whole with each tool.
#[test]
fn a_scrub_back_to_the_start_leaves_an_ellipse_whole() {
    for tool in ["box3d", "ellipse", "selection"] {
        let (mut app, [id]) = drawn([("addon.shapes.ellipse", json!({"x": 20, "y": 20, "width": 100, "height": 60}))]);
        choose_for_ellipses(&mut app, tool);
        let mut panel = bar(app);
        select(&mut panel, &[id]);
        let before = steps(&panel);
        let from = panel.rect_role("Start", Role::LABEL).center();
        panel.drag_hold_between(from, from + vec2(30.0, 0.0));
        assert_eq!(arc(&panel, id).1, EllipseMode::Slice, "{tool}: the scrub previews a slice");
        panel.frame_with(vec![Event::PointerMoved(from)]);
        panel.release();
        assert_eq!(arc(&panel, id), ((0.0, 360.0), EllipseMode::Whole), "{tool}");
        assert_eq!(steps(&panel), before, "{tool}");
        assert_eq!(panel.app().session.tool_options_of("box3d")["arcMode"], "whole", "{tool}");
    }
}

/// A shared Start edit preserves each slice's End, including when its angles meet.
#[test]
fn selected_slices_keep_their_own_end_angles() {
    let slice = |x: f64, end: f64| ("addon.shapes.ellipse", json!({"x": x, "y": 20, "width": 100, "height": 60, "endAngle": end, "arcMode": "pie"}));
    let (app, [a, b]) = drawn([slice(20.0, 90.0), slice(200.0, 180.0)]);
    let mut panel = bar(app);
    select(&mut panel, &[a, b]);
    assert_eq!(number(&panel, "End"), None);
    enter(&mut panel, "Start", "90");
    assert_eq!(arc(&panel, a), ((90.0, 90.0), EllipseMode::Slice));
    assert_eq!(arc(&panel, b), ((90.0, 180.0), EllipseMode::Slice));
}

/// Clicking the mixed X switch edits both boxes without changing their Y and Z switches.
#[test]
fn toggling_a_mixed_box_axis_edits_both_boxes() {
    let cube = |x: f64, x_link: bool, y_link: bool, z_link: bool| {
        ("addon.shapes.box3d", json!({"x": x, "y": 20, "width": 80, "height": 60, "parallelX": x_link, "parallelY": y_link, "parallelZ": z_link}))
    };
    let (app, ids) = drawn([cube(20.0, false, false, true), cube(200.0, true, true, false)]);
    let mut panel = bar(app);
    select(&mut panel, &ids);
    assert_eq!(panel.toggled("X Link"), Some(Mixed::Mixed));
    assert_eq!(panel.toggled("Y Link"), Some(Mixed::Mixed));
    assert_eq!(panel.toggled("Angle Link"), Some(Mixed::Mixed));
    let before = steps(&panel);
    panel.click("X Link");
    panel.frame();
    for (id, y, z) in [(ids[0], false, true), (ids[1], true, false)] {
        let CustomShape::Box3d { parallel_x, parallel_y, parallel_z, .. } = shape(&panel, id) else {
            panic!("expected 3D box {id}");
        };
        assert_eq!((parallel_x, parallel_y, parallel_z), (true, y, z), "{id}");
    }
    assert_eq!(steps(&panel), before + 1);
}

/// Link switches between one radius and four without changing a rectangle, and a corner that rectangles do not share is
/// blank. One typed there leaves their other corners.
#[test]
fn a_rectangles_corners_show_one_by_one_when_unlinked() {
    let radii = [[3.0, 5.0, 7.0, 9.0], [3.0, 6.0, 7.0, 9.0]];
    let (mut app, [a, b]) = drawn([rectangle(20.0, radii[0]), rectangle(200.0, radii[1])]);
    app.run("prefs.set", json!({"key": "singleCornerRadius", "value": true})).unwrap();
    let mut panel = bar(app);
    select(&mut panel, &[a, b]);
    assert_eq!(number(&panel, "Radius"), None, "the corners differ");
    let before = steps(&panel);
    panel.click("Link");
    panel.frame();
    assert!(!panel.app().session.prefs.single_corner_radius);
    assert_eq!(steps(&panel), before, "unlinking changes no rectangle");
    let corners = ["TL", "TR", "BR", "BL"].map(|name| number(&panel, name).map(|r| (r * 1e6).round() / 1e6));
    assert_eq!(corners, [Some(3.0), None, Some(7.0), Some(9.0)]);
    enter(&mut panel, "TR", "11");
    for (id, [tl, _, br, bl]) in [(a, radii[0]), (b, radii[1])] {
        let got = shape(&panel, id).corner_lengths().unwrap().map(|r| (r * 1e6).round() / 1e6);
        assert_eq!(got, [tl, 11.0, br, bl]);
    }
    assert_eq!(steps(&panel), before + 1);
}

/// A value typed for one shape and not finished goes when another shape is selected, with a shape tool and with the
/// Selection tool.
#[test]
fn an_unfinished_value_does_not_move_to_the_next_shape() {
    for tool in ["star", "selection"] {
        let (mut app, [a, b]) = drawn([star(100.0, 5), star(300.0, 5)]);
        app.run("tool.select", json!({ "tool": tool })).unwrap();
        let mut panel = bar(app);
        select(&mut panel, &[a]);
        panel.click_role("Points", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("3+");
        select(&mut panel, &[b]);
        assert_eq!(text(&panel, "Points").as_deref(), Some("5"), "{tool}: the field shows the newly selected star");
        panel.type_text("7");
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!([sides(&panel, a), sides(&panel, b)], [5, 7], "{tool}: the star takes 7, not 3+7");
    }
}

#[test]
fn changing_the_selected_shape_kind_drops_its_unfinished_count() {
    let polygon = ("addon.shapes.polygon", json!({"cx": 100, "cy": 100, "radius": 50, "sides": 5}));
    let (app, [id]) = drawn([polygon]);
    let mut panel = bar(app);
    select(&mut panel, &[id]);
    assert_eq!(number(&panel, "Sides"), Some(5.0));
    panel.click_role("Sides", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
    panel.app().run("addon.shapes.configure", json!({"ids": [id], "isStar": true})).unwrap();
    panel.frame();
    assert_eq!(text(&panel, "Points").as_deref(), Some("5"));
    panel.type_text("7");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(sides(&panel, id), 7);
}

#[test]
fn changing_the_box_tools_shape_kind_drops_its_unfinished_count() {
    let (mut app, _) = drawn([]);
    app.run("tool.select", json!({"tool": "box3d"})).unwrap();
    app.run("tool.setOption", json!({"values": {"shape": "polygon", "sides": 5, "points": 5}})).unwrap();
    let mut panel = bar(app);
    assert_eq!(number(&panel, "Sides"), Some(5.0));
    panel.click_role("Sides", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3+");
    panel.app().run("tool.setOption", json!({"key": "shape", "value": "star"})).unwrap();
    panel.frame();
    assert_eq!(text(&panel, "Points").as_deref(), Some("5"));
    panel.type_text("7");
    panel.key(Key::Enter, Modifiers::NONE);
    assert_eq!(panel.app().session.tool_options()["points"].as_u64(), Some(7));
}

#[test]
fn a_clamped_shape_number_reports_its_range() {
    use craft::ui::runtime::env::Env;
    use craft::ui::text::TextWords;

    let (app, [id]) = drawn([star(100.0, 5)]);
    let mut panel = bar(app);
    select(&mut panel, &[id]);
    enter(&mut panel, "Ratio", "2");
    let CustomShape::Polygon { spoke_ratio, .. } = shape(&panel, id) else { panic!("expected a star") };
    assert_eq!(spoke_ratio, Some(1.0));
    let env = Env::of_root(panel.ctx());
    let words = env.words::<TextWords>();
    let units = env.units();
    let end = |n| units.number(n, 0..=2);
    let expected = words.range_number.fill(&[("low", &end(0.01)), ("high", &end(1.0))]);
    assert_eq!(panel.app().ui.status, expected);
}

/// The whole Control bar with a star or rectangle selected, in a window `width` points wide.
fn whole_bar(shape: (&'static str, Value), width: f32) -> Panel {
    let (mut app, [id]) = drawn([shape]);
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut panel = Panel::new(app, vectorcraft_ui_egui::chrome::control_bar);
    panel.room(vec2(width, 300.0));
    panel.frame();
    panel.frame();
    panel
}

/// A Control bar short of room leaves the shape's other fields out before every other member, then Selection Options
/// and Opacity, then the shape's main fields, and X and Width after them.
#[test]
fn a_narrow_bar_keeps_the_shapes_main_fields_over_opacity() {
    let mut panel = whole_bar(star(100.0, 5), 3000.0);
    let field = |panel: &Panel, name: &str| panel.shows_role(name, Role::SPIN_BUTTON);
    assert!(panel.shows("Reset") && panel.shows("Selection Options") && panel.shows("Opacity:"), "a wide bar shows every member");
    assert!(field(&panel, "X position") && field(&panel, "Width"));
    let (mut main_alone, mut main_left) = (false, false);
    for width in (300_u16..3000).rev().step_by(50) {
        panel.room(vec2(f32::from(width), 300.0));
        panel.frame();
        panel.frame();
        let (points, ratio, reset) = (field(&panel, "Points"), field(&panel, "Ratio"), panel.shows("Reset"));
        let (options, opacity) = (panel.shows("Selection Options"), panel.shows("Opacity:"));
        assert!(options || !reset, "{width}: Selection Options left before Reset");
        assert!(ratio || !(options || opacity), "{width}: Ratio left before Selection Options or Opacity");
        assert!(points || !ratio, "{width}: Points left before Ratio");
        assert!(field(&panel, "X position") || !points, "{width}: X left before Points");
        assert!(field(&panel, "Width") || !points, "{width}: Width left before Points");
        main_alone |= points && ratio && !opacity;
        main_left |= !points && field(&panel, "Width");
    }
    assert!(main_alone && main_left);
}

/// The widths of common screens show the main field of a selected shape beside its X, Y, Width and Height.
#[test]
fn a_laptop_wide_bar_shows_the_shapes_main_field() {
    for (shape, name) in [(star(100.0, 5), "Points"), (rectangle(20.0, [4.0; 4]), "Radius")] {
        let panel = whole_bar(shape, 1728.0);
        for name in [name, "X position", "Width"] {
            assert!(panel.shows_role(name, Role::SPIN_BUTTON), "{name}");
        }
    }
}

/// The bar keeps its picture between changes. Single Corner Radius, set elsewhere, changes the fields it shows.
#[test]
fn the_bar_follows_single_corner_radius() {
    fn window(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        app.tick(ui.ctx());
        app.ui(ui);
    }
    let (mut app, [id]) = drawn([rectangle(20.0, [4.0; 4])]);
    app.run("window.control", json!({})).unwrap();
    app.run("window.control.options", json!({"group": "graphicStyle", "visible": false})).unwrap();
    app.run("select.set", json!({ "ids": [id] })).unwrap();
    let mut panel = Panel::new(app, window);
    panel.room(vec2(3000.0, 1000.0));
    for linked in [true, false, true] {
        panel.app().run("prefs.set", json!({"key": "singleCornerRadius", "value": linked})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(panel.shows_role("TL", Role::SPIN_BUTTON), !linked, "linked {linked}");
    }
}
