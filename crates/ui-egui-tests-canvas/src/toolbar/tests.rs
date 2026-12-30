use egui::accesskit::{Node, Role, Toggled};
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::DialogId;

use super::*;

include!("../../../ui-egui/src/tests/support/toolbar/tests.rs");

use crate::testing::windowed;

/// The field `key` of the open tool-options dialog.
fn field(app: &VectorcraftApp, key: &str) -> Option<serde_json::Value> {
    tool_dialog(app)?.1.get(key).cloned()
}

/// Types `value` into the field `key` of the open tool-options dialog; a value the dialog refuses fails the test.
fn set_field(app: &VectorcraftApp, key: &str, value: serde_json::Value) {
    let (id, _) = tool_dialog(app).expect("the dialog is open");
    let ctx = app.ui_ctx().clone().expect("a window");
    app.dialogs().expect("a window").with(|host| host.set_json_field(&ctx, id, key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Answers the open tool-options dialog with OK or Cancel; the frame's pump takes the answer. A held OK files the
/// answer for the pump and the dialog closes once the pump accepted it.
fn answer(app: &mut VectorcraftApp, ok: bool) {
    let (id, _) = tool_dialog(app).expect("the dialog is open");
    let ctx = app.ui_ctx().clone().expect("a window");
    if ok {
        crate::tests::picks::answer_dialog(app, id, &[], true);
    } else {
        app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(app, &ctx);
    }
    assert!(tool_dialog(app).is_none_or(|(open, _)| open != id), "the dialog took the answer");
}

/// A tool `has_options_dialog` names opens a dialog with nothing selected, so the Properties panel's Tool Options
/// button works for it: a Liquify, a freehand and a drawing tool, and the Blend tool, whose options also have a menu
/// command that needs a blend. A tool without options, or whose options are a panel or need a selection, is left out.
#[test]
fn tools_with_an_options_dialog_open_it_with_nothing_selected() {
    for tool in ["scallop", "paintbrush", "ellipse", vectorcraft_tools::circle::ID, "blend", "shapeBuilder", "eyedropper", "measureInspect"] {
        assert!(has_options_dialog(tool), "{tool}");
        let mut app = windowed(app_with(300, 200));
        open_options(&mut app, tool).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(tool_dialog(&app).is_some(), "{tool} opens a dialog");
    }
    for tool in ["pen", "gradient", "rotate", "typeOnPath", "artboard"] {
        assert!(!has_options_dialog(tool), "{tool}");
    }
}

/// While Home covers the document, options that act on its art, print tiling or view refuse with a reason.
#[test]
fn tool_options_refuse_while_home_covers_the_document() {
    let mut app = windowed(app_with(300, 200));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    app.run("app.home", json!({})).unwrap();
    for tool in ["rotate", "selection", "hand", "zoom", "rotateView", "printTiling"] {
        assert_eq!(open_options(&mut app, tool), Err("the Home screen covers the document".into()), "{tool}");
    }
    assert!(!app.any_dialog_open(), "no dialog opened under the Home screen");
    assert!(app.ui.home.is_some(), "the Home screen stays");
    // With nothing selected, the Home screen is still the reason given, not the empty selection.
    app.session.execute("select.none", &json!({})).unwrap();
    for tool in ["rotate", "selection", "typeOnPath"] {
        assert_eq!(open_options(&mut app, tool), Err("the Home screen covers the document".into()), "{tool} with nothing selected");
    }
    app.run("select.all", json!({})).unwrap();
    app.ui.home = None;
    assert_eq!(open_options(&mut app, "selection").unwrap()["dialog"], "move");
    assert!(app.any_dialog_open(), "on the document, Move opens");

    let mut graph = windowed(app_with(300, 200));
    graph.run("graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 200, "height": 150})).unwrap();
    graph.run("app.home", json!({})).unwrap();
    assert_eq!(open_options(&mut graph, "pieGraph"), Err("the Home screen covers the document".into()));
    assert!(!graph.any_dialog_open());

    let mut text = windowed(app_with(600, 400));
    let path = text.run("path.create", json!({"d": "M100 200 L500 200"})).unwrap()["id"].clone();
    let placed = text.run("text.createInPath", json!({"path": path, "mode": "onPath", "text": "Along", "at": [300, 210]})).unwrap();
    text.run("select.set", json!({"ids": [placed["id"]]})).unwrap();
    text.run("app.home", json!({})).unwrap();
    assert_eq!(open_options(&mut text, "typeOnPath"), Err("the Home screen covers the document".into()));
    assert!(!text.any_dialog_open());
}

/// A double-click on the Rotate View tool's button resets the view's rotation and leaves its zoom, its center and the
/// document as they were; a single click chooses the tool and leaves the rotation.
#[test]
fn double_clicking_the_rotate_view_button_resets_the_rotation() {
    let mut app = app_with(600, 400);
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    app.select_tool("rotateView");
    let ctx = reader();
    let at = tool_rect(&settled(&mut app, &ctx, 0.0, 2000.0), "rotateView").center();
    app.select_tool("selection");
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    settled(&mut app, &ctx, 1.0, 2000.0);
    let state = |app: &VectorcraftApp| {
        let v = app.view().unwrap();
        (v.center, v.zoom, app.session.active().unwrap().revision)
    };
    let before = state(&app);
    click(&mut app, &ctx, 2.0, at, 2000.0);
    assert_eq!((app.session.tool_id(), app.view().unwrap().rotation), ("rotateView", 30.0), "one click chooses the tool");
    click(&mut app, &ctx, 2.15, at, 2000.0);
    assert_eq!(app.view().unwrap().rotation, 0.0, "the second click resets the rotation");
    assert_eq!(state(&app), before);
}

/// Type on a Path opens its options for the selected type on a path only: nothing selected and a path without type refuse.
#[test]
fn type_on_a_path_tools_open_options_for_the_selected_type_on_a_path() {
    for tool in ["typeOnPath", "verticalTypeOnPath"] {
        let mut app = app_with(600, 400);
        app.select_tool(tool);
        assert_eq!(open_options(&mut app, tool), Err("nothing selected".into()), "{tool}");
        let path = app.run("path.create", json!({"d": "M100 200 L500 200"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [path]})).unwrap();
        assert_eq!(open_options(&mut app, tool), Err("no text objects selected".into()), "{tool}");
        let r = app.run("text.createInPath", json!({"path": path, "mode": "onPath", "text": "Along", "at": [300, 210]})).unwrap();
        app.run("select.set", json!({"ids": [r["id"]]})).unwrap();
        open_options(&mut app, tool).unwrap_or_else(|e| panic!("{tool}: {e}"));
    }
}

/// A click on the Blend tool's button while the Blend tool holds a first pick finishes the
/// blend: the tool stays chosen, and the next click on the canvas picks a new first object
/// instead of blending with the first.
#[test]
fn clicking_the_active_blend_tool_button_finishes_the_blend() {
    let mut app = app_with(600, 300);
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    for x in [0, 200] {
        app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 40, "height": 40})).unwrap();
    }
    app.select_tool("blend");
    let ctx = reader();
    let at = tool_rect(&settled(&mut app, &ctx, 0.0, 2000.0), "blend").center();
    let down = |x, y| vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Down, x, y);
    let view = app.view_info();
    app.session.pointer(&down(20.0, 20.0), view).unwrap();
    assert!(app.session.tool_busy(), "the first rectangle is picked");
    let layers = app.session.active().unwrap().doc.layers.clone();
    click(&mut app, &ctx, 1.0, at, 2000.0);
    assert_eq!(app.session.tool_id(), "blend");
    assert!(!app.session.tool_busy(), "the click on the button drops the pick");
    app.session.pointer(&down(220.0, 20.0), view).unwrap();
    assert!(app.session.tool_busy(), "the second rectangle is a new first pick");
    assert_eq!(app.session.active().unwrap().doc.layers, layers, "no blend was made");
}

#[test]
fn polygon_and_star_canvas_counts_persist_without_new_toolbar_dialogs() {
    for (tool, key, count) in [("polygon", "sides", 3), ("star", "points", 7)] {
        let mut app = windowed(app_with(300, 300));
        app.select_tool(tool);
        assert!(open_options(&mut app, tool).is_err(), "upstream toolbar opening behavior stays unchanged");
        assert!(tool_dialog(&app).is_none());
        let objects =
            |app: &VectorcraftApp| app.session.active().unwrap().doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum::<usize>();
        crate::dialogs::open_tool_dialog(&mut app, tool, json!({"x":120,"y":130}));
        assert!(field(&app, if tool == "polygon" { "radius" } else { "radius1" }).is_some());
        set_field(&app, key, json!(count));
        answer(&mut app, true);
        assert_eq!(objects(&app), 1, "deliberate exact-size placement");
        assert_eq!(app.session.tool_options()[key], count);
        for round in 0..3 {
            if round == 2 {
                app.select_tool("ellipse");
                app.select_tool(tool);
            }
            let view = app.view_info();
            // Each round starts clear of the last shape, whose center point and side widget (a live
            // star's too) take a press.
            let (dx, dy) = [(0.0, 0.0), (150.0, 150.0), (0.0, 180.0)][round];
            for (kind, x, y) in [
                (vectorcraft_tools::PointerKind::Down, 50.0 + dx, 50.0 + dy),
                (vectorcraft_tools::PointerKind::Drag, 90.0 + dx, 90.0 + dy),
                (vectorcraft_tools::PointerKind::Up, 90.0 + dx, 90.0 + dy),
            ] {
                app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, x, y), view).unwrap();
            }
            assert_eq!(objects(&app), round + 2);
            let st = app.session.active().unwrap();
            let node = st.doc.node(*st.selection.objects.first().unwrap()).unwrap();
            assert_eq!(node.path_data().unwrap().anchor_count(), if tool == "polygon" { 3 } else { 14 });
        }
        crate::dialogs::open_tool_dialog(&mut app, tool, json!({"x":140,"y":150}));
        assert_eq!(field(&app, key), Some(json!(count)), "reopening uses the chosen count");
        set_field(&app, key, json!(9));
        answer(&mut app, false);
        assert_eq!(objects(&app), 4);
        assert_eq!(app.session.tool_options()[key], count, "Cancel keeps the count");
    }
}

/// The paint chips, drawing modes and the rest of the footer lie inside the rail's columns of tools at one and at two
/// columns (one column shows the current drawing mode alone), with Compact Tools off and on. In two columns each of the
/// three drawing modes has a button of its own, as large as Change Screen Mode's, that sets its mode (#1129): Draw
/// Normal and Draw Behind side by side, Draw Inside and Change Screen Mode under them. The window is tall enough for
/// every tool and the controls under them, which scroll with the tools.
#[test]
fn the_paint_and_drawing_mode_buttons_fit_the_toolbar_width() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let height = 2000.0;
    let one = ["Color (, or Shift+,)", "Gradient (. or Shift+.)", "None (/)", "Draw Normal (Shift+D)", "Change Screen Mode (F)"];
    let modes = ["Draw Normal (Shift+D)", "Draw Behind (Shift+D)", "Draw Inside (Shift+D)"];
    let mut t0 = 0.0;
    for (double, compact) in [(false, false), (false, true), (true, true), (true, false)] {
        app.run("window.toolbarColumns", json!({ "double": double })).unwrap();
        app.run("window.toolbarCompact", json!({ "on": compact })).unwrap();
        let nodes = settled(&mut app, &ctx, t0, height);
        t0 += 10.0;
        let case = format!("double {double}, compact {compact}");
        let tools = cells(&app, &nodes).into_iter().reduce(egui::Rect::union).expect("the rail shows tools");
        for label in one.iter().chain(if double { &modes[..] } else { &[] }) {
            let r = named_rect(&nodes, label);
            assert!(shown(&r), "{case}: {label} is hidden: {r:?}");
            assert!(r.left() >= tools.left() - 0.5 && r.right() <= tools.right() + 0.5, "{case}: {label} {r:?} in {tools:?}");
        }
        if double {
            let [normal, behind, inside] = modes.map(|label| named_rect(&nodes, label));
            let screen = named_rect(&nodes, "Change Screen Mode (F)");
            let near = |a: f32, b: f32| (a - b).abs() < 0.5;
            assert!(near(normal.top(), behind.top()) && near(inside.top(), screen.top()), "{case}: two lines of two");
            assert!(normal.right() <= behind.left() && normal.bottom() <= inside.top(), "{case}: apart");
            for r in [normal, behind, inside] {
                assert!(near(r.width(), screen.width()) && near(r.height(), screen.height()), "{case}: {r:?} against {screen:?}");
            }
        }
    }
    let nodes = settled(&mut app, &ctx, t0, height);
    click(&mut app, &ctx, t0 + 10.0, named_rect(&nodes, modes[1]).center(), height);
    assert_eq!(app.session.draw_mode, vectorcraft_engine::DrawMode::Behind);
}

/// In one column the Color, Gradient and None chips share one line, and one rule across the rail parts the controls
/// under the tools from the tools: it lies between the last tool and Fill and Stroke, and no second rule doubles it.
#[test]
fn the_controls_under_the_tools_share_a_line_under_a_rule() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let nodes = settled(&mut app, &ctx, 0.0, 2000.0);
    let chips = ["Color (, or Shift+,)", "Gradient (. or Shift+.)", "None (/)"].map(|label| named_rect(&nodes, label));
    assert!(chips.iter().all(|r| (r.top() - chips[0].top()).abs() < 0.5), "one line: {chips:?}");
    let last = cells(&app, &nodes).into_iter().max_by(|a, b| a.bottom().total_cmp(&b.bottom())).expect("the rail shows tools");
    // The line fits the column of tools, and the chips do not cover each other.
    assert!(chips.iter().all(|r| r.left() >= last.left() - 0.5 && r.right() <= last.right() + 0.5), "inside {last:?}: {chips:?}");
    assert!(chips.windows(2).all(|w| w[0].right() <= w[1].left() + 0.01), "apart: {chips:?}");
    let proxy = named_rect(&nodes, "Fill and Stroke");
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 2000.0)));
    let out = crate::testing::app_frame(&mut app, &ctx, egui::RawInput { time: Some(1.0), screen_rect, ..Default::default() });
    let flat = crate::tests_labels::flat_painted_shapes(&out.shapes);
    // A rule is a thin horizontal line or bar across most of the rail's width, between the tools and the controls.
    let between = |y: f32| y > last.bottom() && y < proxy.top();
    let across = |left: f32, right: f32| right - left >= last.width() * 0.75 && left < last.right() && right > last.left();
    let rules = flat
        .iter()
        .filter(|shape| match shape {
            egui::Shape::LineSegment { points: [a, b], .. } => (a.y - b.y).abs() < 0.5 && between(a.y) && across(a.x.min(b.x), a.x.max(b.x)),
            egui::Shape::Rect(r) => r.rect.height() <= 2.0 && between(r.rect.center().y) && across(r.rect.left(), r.rect.right()),
            _ => false,
        })
        .count();
    assert_eq!(rules, 1, "one rule lies between the last tool {last:?} and Fill and Stroke {proxy:?}");
}

/// At UI scale 2 the one-column rail's Color, Gradient and None chips still share one line inside the column of tools.
#[test]
fn the_color_chips_share_a_line_at_ui_scale_2() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.session.prefs.ui_scaling = 2.0;
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let nodes = settled(&mut app, &ctx, 0.0, 2000.0);
    assert_eq!(ctx.zoom_factor(), 2.0, "the frames run at UI scale 2");
    let chips = ["Color (, or Shift+,)", "Gradient (. or Shift+.)", "None (/)"].map(|label| named_rect(&nodes, label));
    assert!(chips.iter().all(|r| (r.top() - chips[0].top()).abs() < 0.5), "one line: {chips:?}");
    let last = cells(&app, &nodes).into_iter().max_by(|a, b| a.bottom().total_cmp(&b.bottom())).expect("the rail shows tools");
    assert!(chips.iter().all(|r| r.left() >= last.left() - 0.5 && r.right() <= last.right() + 0.5), "inside {last:?}: {chips:?}");
    assert!(chips.windows(2).all(|w| w[0].right() <= w[1].left() + 0.01), "apart: {chips:?}");
}

/// A screen reader reads the drawing-mode buttons' state as the rail shows it, in every mode: in two columns the
/// current mode's button reads pressed and the other two not pressed; in one column the single button is named for the
/// current mode and cycles the modes, so it reads as a plain button with no pressed state.
#[test]
fn the_drawing_mode_buttons_report_the_current_mode() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    // Draw Inside draws into one selected path.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let modes = [("normal", "Draw Normal (Shift+D)"), ("behind", "Draw Behind (Shift+D)"), ("inside", "Draw Inside (Shift+D)")];
    let mut t0 = 0.0;
    for double in [false, true] {
        app.run("window.toolbarColumns", json!({ "double": double })).unwrap();
        for (current, _) in modes {
            app.run("view.drawMode", json!({ "mode": current })).unwrap();
            let nodes = settled(&mut app, &ctx, t0, 900.0);
            t0 += 10.0;
            for (mode, label) in modes {
                let node = nodes.iter().find(|n| n.label() == Some(label));
                if double {
                    let node = node.unwrap_or_else(|| panic!("two columns, {current:?}: {label} is drawn"));
                    let pressed = if mode == current { Toggled::True } else { Toggled::False };
                    assert_eq!(node.toggled(), Some(pressed), "two columns, {current:?}: {label}");
                } else if mode == current {
                    let node = node.unwrap_or_else(|| panic!("one column, {current:?}: {label} is drawn"));
                    assert_eq!(node.role(), Role::Button, "one column, {current:?}: {label}");
                    assert_eq!(node.toggled(), None, "one column, {current:?}: {label} has no pressed state");
                } else {
                    assert!(node.is_none(), "one column, {current:?}: {label} is not shown");
                }
            }
        }
    }
}

/// #16764: Draw Inside's button is dimmed unless one path, compound path or text is selected, while Draw Normal and
/// Draw Behind stay on. In Draw Inside its button stays on whatever is selected, and a click on it with nothing to draw
/// into keeps the mode without an error.
#[test]
fn draw_inside_is_dimmed_without_one_object_to_draw_into() {
    const INSIDE: &str = "Draw Inside (Shift+D)";
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
    let square = |app: &mut VectorcraftApp, x: u32| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let ids = [10, 40, 70, 100, 130, 160].map(|x| square(&mut app, x));
    let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "Type"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [ids[2], ids[3]]})).unwrap();
    let group = app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [ids[4], ids[5]]})).unwrap();
    let compound = app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap();
    let disabled =
        |nodes: &[Node], label: &str| nodes.iter().find(|n| n.label() == Some(label)).unwrap_or_else(|| panic!("{label} is shown")).is_disabled();
    let mut t = 0.0;
    let cases = [
        ("nothing", vec![], true),
        ("one path", vec![ids[0]], false),
        ("several paths", vec![ids[0], ids[1]], true),
        ("one text", vec![text], false),
        ("one group", vec![group], true),
        ("one compound path", vec![compound], false),
    ];
    for (case, selected, dimmed) in cases {
        app.run("select.set", json!({ "ids": selected })).unwrap();
        let nodes = settled(&mut app, &ctx, t, 2000.0);
        t += 10.0;
        assert_eq!(disabled(&nodes, INSIDE), dimmed, "{case} selected");
        for label in ["Draw Normal (Shift+D)", "Draw Behind (Shift+D)"] {
            assert!(!disabled(&nodes, label), "{case} selected: {label} takes clicks");
        }
    }
    // The compound path is still selected: a click starts Draw Inside in it.
    let nodes = settled(&mut app, &ctx, t, 2000.0);
    click(&mut app, &ctx, t + 1.0, named_rect(&nodes, INSIDE).center(), 2000.0);
    let drawing = |app: &VectorcraftApp| (app.session.draw_mode, app.session.draw_inside.map(|id| id.0));
    let inside = (vectorcraft_engine::DrawMode::Inside, Some(compound));
    assert_eq!(drawing(&app), inside);
    app.run("select.none", json!({})).unwrap();
    let nodes = settled(&mut app, &ctx, t + 10.0, 2000.0);
    assert!(!disabled(&nodes, INSIDE), "the current mode's button stays on");
    let status = app.ui.status.clone();
    click(&mut app, &ctx, t + 11.0, named_rect(&nodes, INSIDE).center(), 2000.0);
    assert_eq!((drawing(&app), &app.ui.status), (inside, &status), "a click keeps the mode and reports nothing");
    // With another path selected, a click on the pressed button draws into that path.
    app.run("select.set", json!({"ids": [ids[0]]})).unwrap();
    let nodes = settled(&mut app, &ctx, t + 20.0, 2000.0);
    click(&mut app, &ctx, t + 21.0, named_rect(&nodes, INSIDE).center(), 2000.0);
    assert_eq!(drawing(&app), (vectorcraft_engine::DrawMode::Inside, Some(ids[0])));
}

/// A Learn link's tool in a collapsed group of the Tools panel opens that group's flyout with the tool in it, and
/// chooses nothing: the rail reveals the located tool.
#[test]
fn a_located_tool_in_a_collapsed_group_opens_its_flyout_on_the_tools_panel() {
    let mut app = app_with(400, 400);
    let ctx = reader();
    let menus = |nodes: &[Node]| nodes.iter().filter(|n| n.role() == Role::Menu).count();
    let row = tool_info("smooth").map(button_name).unwrap_or_default();
    let nodes = settled(&mut app, &ctx, 0.0, 900.0);
    assert_eq!(menus(&nodes), 0, "no flyout before the link");
    assert_eq!(app.run("learn.locateTool", json!({"tool": "smooth"})).unwrap()["location"], "flyout");
    let nodes = settled(&mut app, &ctx, 1.0, 900.0);
    assert!(menus(&nodes) > 0, "the located tool's group opens its flyout");
    assert!(nodes.iter().any(|n| n.label() == Some(row.as_str())), "the flyout lists {row}");
    assert_eq!(app.session.tool_id(), "selection", "the link chooses no tool");
}

/// A tool group's flyout shows a tool's label as written: the Mirror & Cut Tool's row keeps its "&".
#[test]
fn a_flyout_row_shows_the_ampersand_in_its_tools_label() {
    let mut app = app_with(400, 400);
    let ctx = reader();
    let row = tool_info("mirrorCut").map(button_name).unwrap_or_default();
    assert!(row.contains('&'), "the tool's label holds an ampersand: {row}");
    settled(&mut app, &ctx, 0.0, 900.0);
    assert_eq!(app.run("learn.locateTool", json!({"tool": "mirrorCut"})).unwrap()["location"], "flyout");
    let nodes = settled(&mut app, &ctx, 1.0, 900.0);
    let items = [Role::MenuItem, Role::MenuItemCheckBox, Role::MenuItemRadio];
    let rows: Vec<&str> = nodes.iter().filter(|n| items.contains(&n.role())).filter_map(|n| n.label()).collect();
    assert!(rows.contains(&row.as_str()), "the flyout's row is named {row}: {rows:?}");
}

/// How many columns of tool buttons `rects` make.
fn columns(rects: &[egui::Rect]) -> usize {
    let mut lefts: Vec<i32> = rects.iter().map(|r| r.left().round() as i32).collect();
    lefts.sort_unstable();
    lefts.dedup();
    lefts.len()
}

/// Rows of tool buttons by their tops: how many buttons each row holds, top to bottom.
fn row_sizes(rects: &[egui::Rect]) -> Vec<usize> {
    let mut rows: Vec<(i32, usize)> = vec![];
    for r in rects {
        let top = r.top().round() as i32;
        match rows.last_mut() {
            Some((t, n)) if *t == top => *n += 1,
            _ => rows.push((top, 1)),
        }
    }
    rows.into_iter().map(|(_, n)| n).collect()
}

/// `window.toolbarColumns` toggles or sets the columns, refuses a non-boolean, the menu agrees, and the Tools rail lays
/// its buttons out in the columns chosen, Advanced too.
#[test]
fn the_columns_command_toggles_or_sets_the_toolbar_columns() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = reader();
    // 700 pt: too short for the single column, which scrolls instead of turning into two. The buttons it shows whole.
    let laid_out = |app: &mut VectorcraftApp, t0: f64| {
        let nodes = settled(app, &ctx, t0, 700.0);
        cells(app, &nodes).into_iter().filter(shown).collect::<Vec<_>>()
    };
    assert_eq!(app.run("window.toolbarColumns", json!({})).unwrap(), json!(true));
    let two = laid_out(&mut app, 0.0);
    assert_eq!(columns(&two), 2);
    let rows = row_sizes(&two);
    assert_eq!(rows.iter().sum::<usize>(), two.len());
    assert!(rows[..rows.len() - 1].iter().all(|n| *n == 2), "every row but the last is full: {rows:?}");
    assert_eq!(app.run("window.toolbarColumns", json!({"double": true})).unwrap(), json!(true));
    assert_eq!(app.run("window.toolbarColumns", json!({})).unwrap(), json!(false));
    assert_eq!(crate::menus::checked(&app, "window.toolbarColumns", &json!({})), Some(false));
    assert_eq!(columns(&laid_out(&mut app, 1.0)), 1);
    assert!(app.run("window.toolbarColumns", json!({"double": "yes"})).is_err());
    // Advanced (every tool group) is taller still and keeps the column the user chose too.
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    assert_eq!(columns(&laid_out(&mut app, 2.0)), 1);
}

/// The status bar reports a strip that an Edit Toolbar edit closes, and an edit that closes none leaves the status as
/// it was.
#[test]
fn a_toolbar_edit_announces_an_automatic_strip_closure() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("toolbar.addTool", json!({"tool": "star", "slot": 0, "place": "after"})).unwrap();
    app.run("toolbar.addTool", json!({"tool": "spiral", "slot": 1, "place": "group"})).unwrap();
    app.run("window.floatTools", json!({"tool": "star", "floating": true})).unwrap();
    app.status("Previous status");

    app.run("toolbar.removeTool", json!({"tool": "addAnchor"})).unwrap();
    assert_eq!(app.ui.status, "Previous status");

    app.run("toolbar.reset", json!({})).unwrap();
    assert_eq!(app.ui.status, "Closed a tool strip whose group is no longer in the toolbar.");
}

/// The Control bar's lists of the Mirror & Cut tool (Axis, Keep) and of Crop Image (PPI): an entry highlighted with the
/// arrow keys leaves the tool's options as they were, Escape closes the list with nothing changed, and the entry
/// chosen with Enter sets the option without touching the drawing.
#[test]
fn a_highlighted_control_bar_option_applies_only_once_it_is_chosen() {
    use craft::ui::contract::Role as Kind;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let png = vectorcraft_testkit::temp_dir("toolbar-crop-ppi").join("red.png");
    let image = craft_image_codecs::Image::from_raw(
        40,
        40,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [200u8, 40, 40, 255].repeat(40 * 40),
    )
    .unwrap();
    let encoded = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    std::fs::write(&png, encoded).unwrap();
    for (tool, name, key) in [("mirrorCut", "Axis:", "axis"), ("mirrorCut", "Keep:", "keep"), (vectorcraft_tools::cropimage::ID, "PPI", "ppi")] {
        let mut app = app_with(300, 300);
        if tool == vectorcraft_tools::cropimage::ID {
            app.run("file.place", json!({"path": png, "link": true, "at": [100.0, 100.0]})).unwrap();
            app.run("ui.cropImage", json!({})).unwrap();
        } else {
            app.run("tool.select", json!({ "tool": tool })).unwrap();
        }
        assert_eq!(app.session.tool_id(), tool);
        let mut panel = Panel::new(app, control_bar_options);
        let state = |panel: &Panel| {
            let app = panel.app();
            let st = app.session.active().unwrap();
            (app.session.tool_options()[key].clone(), st.doc.clone(), st.history.undo.len())
        };
        let before = state(&panel);
        panel.click_role(name, Kind::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "a highlighted {name} entry changes no option");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "Escape leaves {name} as it was");
        panel.click_role(name, Kind::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let (option, doc, undo) = state(&panel);
        assert_ne!(option, before.0, "Enter sets {name}");
        assert_eq!((doc, undo), (before.1, before.2), "{name} only changes the tool's options");
    }
}

/// A window too short for the tools shows the rail's scroll bar with the pointer away from the rail: a narrow bar,
/// several times taller than wide, inside the rail's end edge. A window tall enough for every tool shows none.
#[test]
fn a_short_tools_rail_shows_its_scroll_bar_at_rest() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let bars = |app: &mut VectorcraftApp, t0: f64, height: f32| {
        let nodes = settled(app, &ctx, t0, height);
        let rail = nodes.iter().find(|n| n.role() == Role::Toolbar && n.label() == Some("Tools")).and_then(bounds).expect("the rail is drawn");
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
        let out = crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(t0 + 0.2), screen_rect, ..Default::default() });
        let mut found = 0;
        for shape in crate::tests_labels::flat_painted_shapes(&out.shapes) {
            if let egui::Shape::Rect(r) = shape {
                let b = r.rect;
                let narrow = b.width() > 0.0 && b.width() <= rail.width() * 0.25 && b.height() >= b.width() * 3.0;
                let at_end = rail.expand(0.5).contains_rect(b) && b.center().x > rail.center().x;
                if narrow && at_end {
                    found += 1;
                }
            }
        }
        found
    };
    assert!(bars(&mut app, 0.0, 400.0) > 0, "a short rail shows its scroll bar with the pointer away");
    assert_eq!(bars(&mut app, 10.0, 2000.0), 0, "a rail with room for every tool shows no scroll bar");
}

/// Dragging the docked Tools panel's scroll bar down to its end brings the controls under the tools into view, down to
/// Edit Toolbar, and leaves the panel one column wide.
#[test]
fn dragging_the_docked_tools_panels_scroll_bar_reaches_its_last_control() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let height = 700.0;
    let nodes = settled(&mut app, &ctx, 0.0, height);
    let rail = nodes.iter().find(|n| n.role() == Role::Toolbar && n.label() == Some("Tools")).and_then(bounds).expect("the rail is drawn");
    let tool = cells(&app, &nodes)[0];
    let edit = |nodes: &[Node]| nodes.iter().find(|n| n.label() == Some("Edit Toolbar")).and_then(bounds).filter(shown);
    assert_eq!(edit(&nodes), None, "Edit Toolbar starts out of view");

    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
    let out = crate::testing::app_frame(&mut app, &ctx, egui::RawInput { time: Some(0.5), screen_rect, ..Default::default() });
    let bar = crate::tests_labels::flat_painted_shapes(&out.shapes)
        .into_iter()
        .filter_map(|shape| if let egui::Shape::Rect(r) = shape { Some(r.rect) } else { None })
        .filter(|b| b.is_positive() && b.left() >= tool.right() && rail.expand(0.5).contains_rect(*b) && b.height() >= b.width() * 3.0)
        .min_by(|a, b| a.width().total_cmp(&b.width()))
        .expect("the rail shows its scroll bar with the pointer away");

    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    let (from, to) = (bar.center(), Pos2::new(bar.center().x, height));
    frame(&mut app, &ctx, 1.0, vec![Event::PointerMoved(from)], height);
    frame(&mut app, &ctx, 1.05, vec![button(from, true)], height);
    for k in 1..=4_u8 {
        frame(&mut app, &ctx, 1.05 + f64::from(k) * 0.05, vec![Event::PointerMoved(from.lerp(to, f32::from(k) / 4.0))], height);
    }
    frame(&mut app, &ctx, 1.4, vec![button(to, false)], height);
    let nodes = settled(&mut app, &ctx, 2.0, height);
    let edit = edit(&nodes).expect("Edit Toolbar is in view at the end of the scroll bar");
    assert!(rail.expand(0.5).contains_rect(edit), "Edit Toolbar lies inside the panel: {edit:?} in {rail:?}");
    assert_eq!(columns(&cells(&app, &nodes).into_iter().filter(shown).collect::<Vec<_>>()), 1, "the panel keeps its one column");
}

/// In a window too short for the Tools panel, the controls under the tools scroll with them: the tool buttons fill
/// the rail down to its bottom edge, Fill and Stroke starts out of view under them, and scrolling to the end brings
/// Fill and Stroke into view under the last tool, at the regular and the largest Tool Icon Size.
#[test]
fn the_tools_panel_controls_scroll_with_the_tools_in_a_short_window() {
    scroll_a_short_tools_rail("regular");
    scroll_a_short_tools_rail("extraLarge");
}

/// [`the_tools_panel_controls_scroll_with_the_tools_in_a_short_window`] at the Tool Icon Size `size`.
fn scroll_a_short_tools_rail(size: &str) {
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("prefs.set", json!({ "key": "toolIconSize", "value": size })).unwrap();
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let height = 560.0;
    let nodes = settled(&mut app, &ctx, 0.0, height);
    let rail = nodes.iter().find(|n| n.role() == Role::Toolbar && n.label() == Some("Tools")).and_then(bounds).expect("the rail is drawn");
    let tools = cells(&app, &nodes);
    let in_view: Vec<&egui::Rect> = tools.iter().filter(|r| shown(r) && r.bottom() <= rail.bottom() + 0.5).collect();
    assert!(in_view.len() < tools.len(), "the window is too short for every tool: {} of {}", in_view.len(), tools.len());
    let pitch = tools[1].top() - tools[0].top();
    let lowest = in_view.iter().map(|r| r.bottom()).fold(f32::MIN, f32::max);
    let bottom = rail.bottom();
    assert!(bottom - lowest < pitch, "the tools fill the rail to its bottom: the last in view ends at {lowest}, the rail at {bottom}");
    let proxy = named_rect(&nodes, "Fill and Stroke");
    assert!(!shown(&proxy) && proxy.top() >= lowest, "Fill and Stroke starts out of view under the tools: {proxy:?} under {rail:?}");

    let wheel = Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let over = tools[0].center();
    for k in 0..10 {
        frame(&mut app, &ctx, 1.0 + f64::from(k) * 0.05, vec![Event::PointerMoved(over), wheel.clone()], height);
    }
    let nodes = settled(&mut app, &ctx, 2.0, height);
    let proxy = named_rect(&nodes, "Fill and Stroke");
    let last = cells(&app, &nodes).into_iter().filter(shown).max_by(|a, b| a.bottom().total_cmp(&b.bottom())).expect("the rail shows tools");
    assert!(shown(&proxy) && proxy.bottom() <= rail.bottom() + 0.5, "Fill and Stroke is in view after scrolling: {proxy:?} in {rail:?}");
    assert!(last.bottom() <= proxy.top(), "the last tool {last:?} stands above Fill and Stroke {proxy:?}");
}

/// In a window too short for a docked toolbar made with New Toolbar, its command buttons and Add Tool… scroll with its
/// tools: its first tool starts in view, scrolling to the end brings the last command button and Add Tool… into view,
/// where a click on the command button runs its command, and scrolling back shows the first tool again. This holds at
/// the regular and the largest Tool Icon Size.
#[test]
fn a_new_toolbars_command_buttons_scroll_with_its_tools_in_a_short_window() {
    scroll_a_short_new_toolbar("regular");
    scroll_a_short_new_toolbar("extraLarge");
}

/// [`a_new_toolbars_command_buttons_scroll_with_its_tools_in_a_short_window`] at the Tool Icon Size `size`.
fn scroll_a_short_new_toolbar(size: &str) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    app.run("shape.rectangle", json!({"x": 80, "y": 50, "width": 30, "height": 30})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("prefs.set", json!({ "key": "toolIconSize", "value": size })).unwrap();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    for tool in ["artboard", "slice"] {
        app.run("toolbar.addTool", json!({"tool": tool, "toolbar": "Mine"})).unwrap();
    }
    // More buttons than the window has room for, with Group as the last.
    for command in (1..=25).map(|n| format!("select.recall{n}")).chain(["object.group".to_owned()]) {
        app.run("toolbar.addCommand", json!({"command": command, "toolbar": "Mine"})).unwrap();
    }
    app.run("window.toolbar.dock", json!({"name": "Mine"})).unwrap();

    let height = 560.0;
    let nodes = settled(&mut app, &ctx, 0.0, height);
    let rail = nodes.iter().find(|n| n.role() == Role::Toolbar && n.label() == Some("Mine")).and_then(bounds).expect("the toolbar is drawn");
    // Where the toolbar shows its button named `label`; other panels can have a button of the same name.
    let in_view = |nodes: &[Node], label: &str| {
        nodes
            .iter()
            .filter(|n| n.role() == Role::Button && n.label() == Some(label))
            .filter_map(bounds)
            .find(|r| shown(r) && rail.expand(0.5).contains_rect(*r))
    };
    assert!(in_view(&nodes, "Artboard Tool").is_some(), "{size}: the first tool starts in view");
    assert_eq!(in_view(&nodes, "Group"), None, "{size}: the window is too short for the last command button");
    assert_eq!(in_view(&nodes, "Add Tool…"), None, "{size}: Add Tool… starts out of view under the command buttons");

    let scroll = |app: &mut VectorcraftApp, t0: f64, by: f32| {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, by),
            modifiers: Default::default(),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        for k in 0..10 {
            frame(app, &ctx, t0 + f64::from(k) * 0.05, vec![Event::PointerMoved(rail.center()), wheel.clone()], height);
        }
        settled(app, &ctx, t0 + 1.0, height)
    };
    let nodes = scroll(&mut app, 1.0, -400.0);
    let group = in_view(&nodes, "Group").unwrap_or_else(|| panic!("{size}: the last command button is in view after scrolling"));
    let add = in_view(&nodes, "Add Tool…").unwrap_or_else(|| panic!("{size}: Add Tool… is in view after scrolling"));
    assert!(group.bottom() <= add.top(), "{size}: Add Tool… {add:?} stays under the command buttons {group:?}");
    let selected = |app: &VectorcraftApp| app.session.active().expect("a document is open").selection.objects.len();
    assert_eq!(selected(&app), 2);
    click(&mut app, &ctx, 3.0, group.center(), height);
    assert_eq!(selected(&app), 1, "{size}: a click on the button groups the two objects");

    let nodes = scroll(&mut app, 4.0, 400.0);
    assert!(in_view(&nodes, "Artboard Tool").is_some(), "{size}: scrolling back shows the first tool");
}

/// What Tool Icon Size changes in a settled frame of the Tools panel, and what it leaves alone.
struct SizedRail {
    /// A tool's button and its glyph.
    button: egui::Rect,
    glyph: egui::Rect,
    /// Every tool button together.
    tools: egui::Rect,
    /// The controls under the tools: the Fill and Stroke pair, the first color chip, a drawing mode, the screen mode and
    /// Edit Toolbar.
    footer: [egui::Rect; 5],
    /// Change Screen Mode's glyph.
    footer_glyph: egui::Rect,
    /// A button of the panels' icon column.
    panel_icon: egui::Rect,
}

/// The controls of [`SizedRail::footer`], by name.
const SIZED_FOOTER: [&str; 5] = ["Fill and Stroke", "Color (, or Shift+,)", "Draw Normal (Shift+D)", "Change Screen Mode (F)", "Edit Toolbar"];

/// `app`'s Tools panel at the Tool Icon Size `size`, set while the app runs, in a window tall enough for all of it.
fn sized_rail(app: &mut VectorcraftApp, ctx: &egui::Context, t0: f64, size: &str) -> SizedRail {
    app.run("prefs.set", json!({ "key": "toolIconSize", "value": size })).unwrap();
    let height = 2000.0;
    let nodes = settled(app, ctx, t0, height);
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
    let out = crate::testing::app_frame(app, ctx, egui::RawInput { time: Some(t0 + 0.2), screen_rect, ..Default::default() });
    let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
    let button = tool_rect(&nodes, "selection");
    let swatches = tl!("Swatches").to_string();
    let panel_icon = nodes.iter().find(|n| n.role() == Role::Button && n.label() == Some(swatches.as_str())).and_then(bounds);
    SizedRail {
        button,
        glyph: glyph_square(&shapes, button),
        footer_glyph: glyph_square(&shapes, named_rect(&nodes, "Change Screen Mode (F)")),
        tools: cells(app, &nodes).into_iter().reduce(egui::Rect::union).expect("the rail shows tools"),
        footer: SIZED_FOOTER.map(|label| named_rect(&nodes, label)),
        panel_icon: panel_icon.expect("the icon column draws Swatches"),
    }
}

/// User Interface › Tool Icon Size enlarges the Tools panel's buttons and glyphs together, and the controls under them,
/// from one size to the next while the app runs: in one and two columns, with Compact Tools off and on and at UI scales
/// 1 and 2. The glyph stays centered in its button, the controls stay inside the width of the tools and apart, the
/// panels' icon column keeps its size, and going back to Regular restores the first layout.
#[test]
fn tool_icon_size_enlarges_the_tools_and_the_controls_under_them() {
    for (scale, double, compact) in [(1.0, false, false), (1.0, true, true), (2.0, true, false), (2.0, false, true)] {
        let mut app = app_with(200, 200);
        let ctx = reader();
        app.session.prefs.ui_scaling = scale;
        app.run("window.toolbarColumns", json!({ "double": double })).unwrap();
        app.run("window.toolbarCompact", json!({ "on": compact })).unwrap();
        let [regular, large, largest, back] =
            [(0.0, "regular"), (10.0, "large"), (20.0, "extraLarge"), (30.0, "regular")].map(|(t0, size)| sized_rail(&mut app, &ctx, t0, size));
        let case = format!("scale {scale}, double {double}, compact {compact}");
        for (small, big) in [(&regular, &large), (&large, &largest)] {
            assert!(big.button.width() > small.button.width(), "{case}: the button grows: {:?} to {:?}", small.button, big.button);
            assert!(big.glyph.width() > small.glyph.width(), "{case}: the glyph grows: {:?} to {:?}", small.glyph, big.glyph);
            let (before, after) = (small.footer_glyph, big.footer_glyph);
            assert!(after.width() > before.width(), "{case}: the glyphs under the tools grow: {before:?} to {after:?}");
            assert!(big.tools.width() > small.tools.width(), "{case}: the panel widens: {:?} to {:?}", small.tools, big.tools);
            for ((label, before), after) in SIZED_FOOTER.iter().zip(small.footer).zip(big.footer) {
                assert!(after.width() > before.width(), "{case}: {label} grows: {before:?} to {after:?}");
                let inside = after.left() >= big.tools.left() - 0.5 && after.right() <= big.tools.right() + 0.5;
                assert!(shown(&after) && inside, "{case}: {label} {after:?} is inside the width of {:?}", big.tools);
            }
            for pair in big.footer.windows(2) {
                assert!(pair[0].bottom() <= pair[1].top() + 0.5, "{case}: {:?} is above {:?}", pair[0], pair[1]);
            }
            assert!((big.glyph.center() - big.button.center()).length() < 0.01, "{case}: {:?} is centered in {:?}", big.glyph, big.button);
            assert!((big.panel_icon.size() - small.panel_icon.size()).length() < 0.01, "{case}: the panels' icons keep their size");
        }
        for (percent, sized) in [(125.0, &large), (150.0, &largest)] {
            let expected = regular.button.width() * percent / 100.0;
            assert!((sized.button.width() - expected).abs() <= 1.0, "{case}: {:?} is {percent}% of {:?}", sized.button, regular.button);
        }
        assert_eq!((back.button, back.glyph, back.tools), (regular.button, regular.glyph, regular.tools), "{case}: Regular is restored");
        assert_eq!((back.footer, back.footer_glyph), (regular.footer, regular.footer_glyph), "{case}: the controls are restored");
        assert_eq!(app.ui.toolbar_compact, compact, "{case}: Compact Tools keeps its own setting");
    }
}

/// Compact Tools packs the tools tighter at every Tool Icon Size: its buttons are smaller than the regular ones of the
/// same size and larger than the compact ones of the size below.
#[test]
fn compact_tools_stay_the_tighter_layout_at_every_tool_icon_size() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let mut t0 = 0.0;
    let mut below = 0.0;
    for size in ["regular", "large", "extraLarge"] {
        let [compact, comfortable] = [true, false].map(|on| {
            app.run("window.toolbarCompact", json!({ "on": on })).unwrap();
            t0 += 10.0;
            sized_rail(&mut app, &ctx, t0, size).button.width()
        });
        assert!(below < compact && compact < comfortable, "{size}: {below}, then {compact} compact and {comfortable} comfortable");
        below = compact;
    }
}

/// The tool rail's and the icon column's glyphs (`size.icon.lg`) are no larger than the framework's rail glyphs, cover
/// whole pixels at 1x, 1.5x and 2x, and leave a framework compact inline gap on each side inside a tool button and an
/// icon cell at UI scales 1 and 2. The app's inline gap spaces the groups around the buttons.
#[test]
fn rail_and_icon_column_glyphs_leave_room_in_their_buttons() {
    use craft::theme::{AppSizes, Size};
    use craft::ui::runtime::env::{Env, RootEnv};
    use craft::ui::testing::Fixture;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    let tokens = |sizes: Arc<AppSizes>, density: Size| {
        let seen = Rc::new(Cell::new(None));
        let seen_in = Rc::clone(&seen);
        let mut fixture = Fixture::new(move |ui| {
            let env = Env::of(ui);
            let t = env.tokens.tokens();
            seen_in.set(Some(t.size.icon.lg));
        });
        let mut root = RootEnv::new().density(density);
        root.sizes = sizes;
        fixture.root(root);
        fixture.frame(vec![]);
        seen.get().expect("the fixture drew a frame")
    };
    for density in [Size::Compact, Size::Comfortable] {
        let glyph = tokens(crate::theme::app_sizes(), density);
        let framework = tokens(Arc::new(AppSizes::default()), density);
        assert!(glyph <= framework, "{density:?}: {glyph}-point rail glyphs, the framework's {framework}");
        for ppp in [1.0_f32, 1.5, 2.0] {
            let pixels = glyph * ppp;
            assert!((pixels - pixels.round()).abs() < 1e-3, "{density:?}: a {glyph}-point glyph covers {pixels} pixels at {ppp}x");
        }
    }
    let glyph = tokens(crate::theme::app_sizes(), Size::Compact);
    let gap = craft::theme::sizes::builtin(Size::Compact).base.space.gap.inline;
    for scale in [1.0_f32, 2.0] {
        let mut app = app_with(200, 200);
        let ctx = reader();
        app.session.prefs.ui_scaling = f64::from(scale);
        let nodes = settled(&mut app, &ctx, 0.0, 2000.0);
        assert_eq!(ctx.zoom_factor(), scale, "the frames run at UI scale {scale}");
        let tool = tool_rect(&nodes, "selection");
        let swatches = tl!("Swatches").to_string();
        let cell = nodes
            .iter()
            .find(|n| n.role() == Role::Button && n.label() == Some(swatches.as_str()))
            .and_then(bounds)
            .expect("the icon column draws Swatches");
        for (what, r) in [("tool button", tool), ("icon cell", cell)] {
            let side = r.width().min(r.height());
            assert!(glyph + 2.0 * gap <= side + 0.01, "scale {scale}: a {glyph}-point glyph and {gap}-point gaps fit the {what} {r:?}");
        }
    }
}

/// One column of tools in a window tall enough for all of them at UI scale `scale`: the screen-reader nodes and the
/// painted shapes of a settled frame.
fn one_column_frame(scale: f32) -> (Vec<Node>, Vec<egui::Shape>) {
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.session.prefs.ui_scaling = f64::from(scale);
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let height = 2000.0;
    let nodes = settled(&mut app, &ctx, 0.0, height);
    assert_eq!(ctx.zoom_factor(), scale, "the frames run at UI scale {scale}");
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
    let out = crate::testing::app_frame(&mut app, &ctx, egui::RawInput { time: Some(0.3), screen_rect, ..Default::default() });
    (nodes, crate::tests_labels::flat_painted_shapes(&out.shapes))
}

/// The tool buttons draw their glyphs 18 points square (18 pixels at UI scale 1, 36 at 2), centered in the 28-point
/// button, while the icon column's glyphs stay 20 points square and Fill and Stroke keeps its 28 by 41 points.
#[test]
fn tool_glyphs_draw_18_points_square_in_their_buttons() {
    for scale in [1.0_f32, 2.0] {
        let (nodes, shapes) = one_column_frame(scale);
        for tool in ["selection", "rectangle", "pen", "type"] {
            let button = tool_rect(&nodes, tool);
            assert!(square_of(button, 28.0), "scale {scale}: {tool}'s button {button:?}");
            let glyph = glyph_square(&shapes, button);
            assert!(square_of(glyph, 18.0), "scale {scale}: {tool}'s glyph {glyph:?}");
            let pixels = glyph.width() * scale;
            assert!((pixels - 18.0 * scale).abs() < 0.01, "scale {scale}: {tool}'s glyph covers {pixels} pixels");
            let (left, right) = (glyph.left() - button.left(), button.right() - glyph.right());
            let (top, bottom) = (glyph.top() - button.top(), button.bottom() - glyph.bottom());
            assert!((left - right).abs() < 0.01 && (top - bottom).abs() < 0.01, "scale {scale}: {tool}'s glyph {glyph:?} centered in {button:?}");
        }
        let swatches = tl!("Swatches").to_string();
        let cell = nodes
            .iter()
            .find(|n| n.role() == Role::Button && n.label() == Some(swatches.as_str()))
            .and_then(bounds)
            .expect("the icon column draws Swatches");
        let glyph = glyph_square(&shapes, cell);
        assert!(square_of(glyph, 20.0), "scale {scale}: the icon column's glyph {glyph:?}");
        let proxy = named_rect(&nodes, "Fill and Stroke");
        assert!((proxy.width() - 28.0).abs() < 0.01 && (proxy.height() - 41.0).abs() < 0.01, "scale {scale}: Fill and Stroke {proxy:?}");
    }
}

/// The points that outline a painted shape: a path's points, or a mesh's visible vertices (its feathered edge's
/// transparent ones left out).
fn outline(shape: &egui::Shape) -> Vec<Pos2> {
    match shape {
        egui::Shape::Path(path) => path.points.clone(),
        egui::Shape::Mesh(mesh) => mesh.vertices.iter().filter(|v| v.color.a() > 0).map(|v| v.pos).collect(),
        other => panic!("an outline of {other:?}"),
    }
}

/// The corner triangle of a tool group's button stays clear of the glyph: its long edge lies beyond the glyph square's
/// bottom end corner, at UI scales 1 and 2.
#[test]
fn tool_group_triangles_clear_the_glyphs() {
    for scale in [1.0_f32, 2.0] {
        let (nodes, shapes) = one_column_frame(scale);
        for tool in ["rectangle", "pen", "type"] {
            let button = tool_rect(&nodes, tool);
            let glyph = glyph_square(&shapes, button);
            let triangle = painted_in(&shapes, button)
                .into_iter()
                .find(|shape| shape.visual_bounding_rect().min.x > button.center().x && shape.visual_bounding_rect().min.y > button.center().y)
                .unwrap_or_else(|| panic!("scale {scale}: {tool}'s button paints its group's triangle"));
            let edge = outline(triangle).iter().map(|p| p.x + p.y).fold(f32::INFINITY, f32::min);
            let corner = glyph.right() + glyph.bottom();
            assert!(edge > corner, "scale {scale}: {tool}'s triangle edge at x + y = {edge} clears its glyph {glyph:?} (corner at {corner})");
        }
    }
}

/// The textures the frames of one test uploaded, kept as their pixels are now: a full upload replaces a texture, a
/// partial one writes its region into it, and a free drops it.
#[derive(Default)]
struct Textures(std::collections::HashMap<egui::TextureId, egui::ColorImage>);

impl Textures {
    /// Applies a frame's texture changes.
    fn apply(&mut self, delta: &egui::TexturesDelta) {
        for (id, changes) in &delta.set {
            for change in changes {
                let egui::ImageData::Color(image) = &change.image;
                match change.pos {
                    None => {
                        self.0.insert(*id, (**image).clone());
                    }
                    Some([x0, y0]) => {
                        let kept = self.0.get_mut(id).unwrap_or_else(|| panic!("a partial upload to {id:?} follows a full one"));
                        for y in 0..image.size[1] {
                            for x in 0..image.size[0] {
                                kept.pixels[(y0 + y) * kept.size[0] + x0 + x] = image.pixels[y * image.size[0] + x];
                            }
                        }
                    }
                }
            }
        }
        for id in &delta.free {
            self.0.remove(id);
        }
    }

    /// Whether `id` is uploaded, not freed, and has a pixel that is not fully transparent.
    fn live(&self, id: egui::TextureId) -> bool {
        self.0.get(&id).is_some_and(|image| image.pixels.iter().any(|p| p.a() > 0))
    }
}

/// One whole app frame in a window of `size`, keeping `textures` up to date; returns its nodes and output.
fn tracked_frame(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    textures: &mut Textures,
    time: f64,
    events: Vec<Event>,
    size: egui::Vec2,
) -> (Vec<Node>, egui::FullOutput) {
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, size));
    let mut out =
        crate::testing::part_frame_uploads(app, ctx, egui::RawInput { time: Some(time), events, screen_rect, ..Default::default() }, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
        });
    textures.apply(&out.textures_delta);
    out.textures_delta.clear();
    let nodes = out.platform_output.accesskit_update.take().map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default();
    (nodes, out)
}

/// The Tools rail's rect.
fn tools_rail(nodes: &[Node]) -> egui::Rect {
    nodes.iter().find(|n| n.role() == Role::Toolbar && n.label() == Some("Tools")).and_then(bounds).expect("the Tools rail is drawn")
}

/// The rail button named by one of `tools`, as the rail draws a slot under the name of the tool it shows.
fn slot_button(nodes: &[Node], rail: egui::Rect, tools: &[&str]) -> Option<egui::Rect> {
    let names: Vec<String> = tools.iter().filter_map(|id| tool_info(id).map(button_name)).collect();
    nodes
        .iter()
        .filter(|n| n.role() == Role::Button && n.toggled().is_some() && n.label().is_some_and(|l| names.iter().any(|name| name == l)))
        .filter_map(bounds)
        .find(|r| rail.expand(0.5).contains_rect(*r) || !shown(r))
}

/// The row of `tool` in an open flyout menu, looked up apart from the rail's buttons.
fn flyout_row(nodes: &[Node], tool: &str) -> Option<egui::Rect> {
    let name = tool_info(tool).map(button_name)?;
    nodes
        .iter()
        .filter(|n| matches!(n.role(), Role::MenuItem | Role::MenuItemCheckBox | Role::MenuItemRadio) && n.label() == Some(name.as_str()))
        .find_map(bounds)
}

/// Every slot of the toolbar layout has its rail button, and each fully visible button paints an icon: a textured shape with
/// a tint that is not fully transparent, over a texture that is live in `textures`.
fn assert_slots_show_icons(app: &VectorcraftApp, nodes: &[Node], out: &egui::FullOutput, textures: &Textures, label: &str) {
    use egui::epaint::Shape;
    let rail = tools_rail(nodes);
    let painted = crate::tests::labels::painted_shapes(&out.shapes);
    let mut in_view = 0;
    let mut missing = Vec::new();
    for (_, tools) in slots(app) {
        let Some(cell) = slot_button(nodes, rail, &tools) else {
            missing.push(format!("{tools:?}: no rail button"));
            continue;
        };
        // Accessibility clips a square slot to the scroller. A sliver can show the button's edge
        // with the centered glyph entirely offscreen.
        if !shown(&cell) || (cell.width() - cell.height()).abs() > 0.5 {
            continue;
        }
        in_view += 1;
        let inner = cell.shrink(2.0);
        let icon = painted.iter().any(|(shape, transform, clip)| {
            clip.intersects(inner)
                && match shape {
                    Shape::Mesh(mesh) => {
                        (*transform * mesh.calc_bounds()).intersects(inner)
                            && mesh.texture_id != egui::TextureId::default()
                            && textures.live(mesh.texture_id)
                            && mesh.vertices.iter().any(|v| v.color.a() > 0)
                    }
                    Shape::Rect(r) => {
                        (*transform * r.rect).intersects(inner)
                            && r.fill_texture_id() != egui::TextureId::default()
                            && textures.live(r.fill_texture_id())
                            && r.fill.a() > 0
                    }
                    _ => false,
                }
        });
        if !icon {
            missing.push(format!("{tools:?} at {cell:?}: no visible icon"));
        }
    }
    assert!(in_view > 0, "{label}: the rail shows tool slots");
    assert!(missing.is_empty(), "{label}: {missing:#?}");
}

/// Direct Selection picked from its flyout by a right click and by a press held on its slot, and by its key, in the
/// Basic and Advanced toolbars, in one and two columns, at 1.5x and in a short scrolled rail, leaves a visible icon
/// in every fully visible Tools rail slot (#10208).
#[test]
fn selecting_direct_selection_keeps_tool_icons_visible() {
    let mut app = app_with(300, 300);
    let ctx = reader();
    let mut tex = Textures::default();
    let away = |p: Pos2| Event::PointerMoved(p);
    let button =
        |at: Pos2, which: PointerButton, pressed: bool| Event::PointerButton { pos: at, button: which, pressed, modifiers: Default::default() };
    let wheel = |dy: f32| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, dy),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let menu_open = |nodes: &[Node]| nodes.iter().any(|n| n.role() == Role::Menu);
    let mut t = 0.0;
    // Settles a few frames; returns the last one.
    let settle = |app: &mut VectorcraftApp, tex: &mut Textures, t: &mut f64, size: egui::Vec2| {
        let mut last = None;
        for _ in 0..4 {
            last = Some(tracked_frame(app, &ctx, tex, *t, vec![away(egui::pos2(size.x * 0.6, size.y * 0.5))], size));
            *t += 0.05;
        }
        last.expect("frames ran")
    };
    // The Direct Selection slot shows Group Selection, so its rail button cannot pick Direct Selection and only the
    // flyout's row can; Selection is the current tool.
    let show_group_selection = |app: &mut VectorcraftApp, tex: &mut Textures, t: &mut f64, size: egui::Vec2| {
        app.run("tool.select", json!({ "tool": "groupSelection" })).unwrap();
        settle(app, tex, t, size);
        app.run("tool.select", json!({ "tool": "selection" })).unwrap();
        let (nodes, _) = settle(app, tex, t, size);
        let rail = tools_rail(&nodes);
        assert!(slot_button(&nodes, rail, &["directSelection"]).is_none(), "no rail button picks Direct Selection");
        slot_button(&nodes, rail, &["groupSelection"]).expect("the slot shows Group Selection").center()
    };

    // 1. Basic toolbar at the issue's window size: right-click the slot, then click Direct Selection's row.
    let size = egui::vec2(1523.0, 900.0);
    let (nodes, out) = settle(&mut app, &mut tex, &mut t, size);
    assert_slots_show_icons(&app, &nodes, &out, &tex, "initial");
    let slot = show_group_selection(&mut app, &mut tex, &mut t, size);
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(slot), button(slot, PointerButton::Secondary, true)], size);
    let (nodes, out) = tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(slot, PointerButton::Secondary, false)], size);
    t += 0.1;
    assert!(menu_open(&nodes), "a right click opens the slot's flyout");
    assert_slots_show_icons(&app, &nodes, &out, &tex, "right-click flyout open");
    let row = flyout_row(&nodes, "directSelection").expect("the flyout lists Direct Selection").center();
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(row), button(row, PointerButton::Primary, true)], size);
    tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(row, PointerButton::Primary, false)], size);
    t += 0.1;
    assert_eq!(app.session.tool_id(), "directSelection", "the flyout's row picks Direct Selection");
    for k in 0..4 {
        let (nodes, out) = settle(&mut app, &mut tex, &mut t, size);
        assert!(!menu_open(&nodes), "picking a row closes the flyout");
        assert_slots_show_icons(&app, &nodes, &out, &tex, &format!("after the right-click row, settle {k}"));
    }

    // 2. Advanced toolbar at 1.5x, after several flyouts have uploaded their icons: the A key.
    ctx.set_pixels_per_point(1.5);
    app.run("window.toolbarAdvanced", json!({ "advanced": true })).unwrap();
    app.run("tool.select", json!({ "tool": "selection" })).unwrap();
    let (nodes, out) = settle(&mut app, &mut tex, &mut t, size);
    assert_slots_show_icons(&app, &nodes, &out, &tex, "advanced at 1.5x");
    for group in ["pen", "rectangle", "paintbrush", "eraser", "rotate", "freeTransform", "columnGraph"] {
        let (nodes, _) = settle(&mut app, &mut tex, &mut t, size);
        let p = slot_button(&nodes, tools_rail(&nodes), &[group]).unwrap_or_else(|| panic!("{group}'s slot is drawn")).center();
        tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(p), button(p, PointerButton::Secondary, true)], size);
        let (nodes, _) = tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(p, PointerButton::Secondary, false)], size);
        assert!(menu_open(&nodes), "a right click opens {group}'s flyout");
        let escape = |pressed| Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        tracked_frame(&mut app, &ctx, &mut tex, t + 0.1, vec![escape(true)], size);
        tracked_frame(&mut app, &ctx, &mut tex, t + 0.15, vec![escape(false)], size);
        t += 0.2;
        let (nodes, _) = settle(&mut app, &mut tex, &mut t, size);
        assert!(!menu_open(&nodes), "Escape closes {group}'s flyout");
    }
    let key_a = |pressed| Event::Key { key: egui::Key::A, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![key_a(true)], size);
    tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![key_a(false)], size);
    t += 0.1;
    assert_eq!(app.session.tool_id(), "directSelection", "A picks Direct Selection");
    for k in 0..4 {
        let (nodes, out) = settle(&mut app, &mut tex, &mut t, size);
        assert_slots_show_icons(&app, &nodes, &out, &tex, &format!("advanced after A, settle {k}"));
    }

    // 3. Basic toolbar in two columns, in a short window: hold the press on the slot, then release on Direct
    // Selection's row.
    ctx.set_pixels_per_point(1.0);
    app.run("window.toolbarAdvanced", json!({ "advanced": false })).unwrap();
    app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
    let short = egui::vec2(1200.0, 560.0);
    let slot = show_group_selection(&mut app, &mut tex, &mut t, short);
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(slot), button(slot, PointerButton::Primary, true)], short);
    let mut held = Vec::new();
    for k in 1..=10 {
        held = tracked_frame(&mut app, &ctx, &mut tex, t + f64::from(k) * 0.1, vec![], short).0;
    }
    t += 1.1;
    assert!(menu_open(&held), "holding the press opens the slot's flyout");
    let row = flyout_row(&held, "directSelection").expect("the held flyout lists Direct Selection").center();
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(row)], short);
    tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(row, PointerButton::Primary, false)], short);
    t += 0.1;
    assert_eq!(app.session.tool_id(), "directSelection", "releasing the hold on the row picks Direct Selection");
    for k in 0..4 {
        let (nodes, out) = settle(&mut app, &mut tex, &mut t, short);
        assert_slots_show_icons(&app, &nodes, &out, &tex, &format!("two columns after the held row, settle {k}"));
    }

    // 4. One column in a short window, so the rail scrolls: the right-click row again, then scroll the rail down and
    // back up.
    app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
    let short = egui::vec2(1200.0, 600.0);
    let slot = show_group_selection(&mut app, &mut tex, &mut t, short);
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(slot), button(slot, PointerButton::Secondary, true)], short);
    let (nodes, _) = tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(slot, PointerButton::Secondary, false)], short);
    t += 0.1;
    assert!(menu_open(&nodes), "a right click opens the slot's flyout in one column");
    let row = flyout_row(&nodes, "directSelection").expect("the flyout lists Direct Selection").center();
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(row), button(row, PointerButton::Primary, true)], short);
    tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![button(row, PointerButton::Primary, false)], short);
    t += 0.1;
    assert_eq!(app.session.tool_id(), "directSelection", "the row picks Direct Selection in one column");
    let (nodes, out) = settle(&mut app, &mut tex, &mut t, short);
    assert_slots_show_icons(&app, &nodes, &out, &tex, "one column after the row");

    // The hover point and the landmark come from the settled rail, not from a frame with the flyout open.
    let rail = tools_rail(&nodes);
    let over_rail = rail.center();
    let top = named_rect(&nodes, "Fill and Stroke");
    for k in 0..6 {
        tracked_frame(&mut app, &ctx, &mut tex, t + f64::from(k) * 0.05, vec![away(over_rail), wheel(-120.0)], short);
    }
    t += 0.3;
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(over_rail)], short);
    let (nodes, out) = tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![away(over_rail)], short);
    t += 0.1;
    let down = named_rect(&nodes, "Fill and Stroke");
    assert!(down.top() < top.top() - 1.0, "scrolling down moves Fill and Stroke up the rail: {top:?} to {down:?}");
    assert_slots_show_icons(&app, &nodes, &out, &tex, "one column scrolled down");
    for k in 0..6 {
        tracked_frame(&mut app, &ctx, &mut tex, t + f64::from(k) * 0.05, vec![away(over_rail), wheel(120.0)], short);
    }
    t += 0.3;
    tracked_frame(&mut app, &ctx, &mut tex, t, vec![away(over_rail)], short);
    let (nodes, out) = tracked_frame(&mut app, &ctx, &mut tex, t + 0.05, vec![away(over_rail)], short);
    let up = named_rect(&nodes, "Fill and Stroke");
    assert!((up.top() - top.top()).abs() < 0.5, "scrolling back up returns Fill and Stroke: {top:?}, then {up:?}");
    assert_slots_show_icons(&app, &nodes, &out, &tex, "one column scrolled back up");
}
