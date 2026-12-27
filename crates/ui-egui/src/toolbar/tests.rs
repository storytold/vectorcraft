use egui::accesskit::{Node, Role, Toggled};
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use craft::ui::dialog::DialogId;
use craft::ui::rails::ToolTips as _;

use super::*;

#[test]
fn saved_slot_keys_keep_their_order_when_circle_moves() {
    assert_eq!(
        ["circle", "curvatureCircle", "polygon", "paintbrush"].map(slot_id),
        ["ellipse", "circle", "curvatureCircle", "flare"].map(|tool| slot_id(tool) + 1)
    );
}

/// The Shared Points tool joined a group in the middle of the catalog without moving the slots saved before it.
#[test]
fn the_shared_points_tool_moves_no_saved_slot() {
    assert_eq!(slot_id("selectByPath"), slot_id("groupSelection") + 1);
}

/// The Shared Points tool follows Group Selection in the flyout of Direct Selection, in the Basic and the Advanced
/// toolbar.
#[test]
fn the_shared_points_tool_follows_group_selection_in_the_flyout() {
    for advanced in [false, true] {
        let slots = shipped_slots(advanced);
        let (_, slot) = slots.iter().find(|(_, tools)| tools[0] == "directSelection").unwrap();
        let place = |tool: &str| slot.iter().position(|t| *t == tool).unwrap();
        assert_eq!(place(vectorcraft_tools::shared::ID), place("groupSelection") + 1, "advanced: {advanced}");
    }
}

#[test]
fn a_custom_polygon_slot_keeps_its_saved_star_selection() {
    let tools = ["polygon", "star"];
    let mut bar: CustomToolbar = serde_json::from_value(json!({"id": 1, "name": "Shapes", "slots": [tools]})).unwrap();
    // In the saved order, Polygon, Star and Flare came directly before Paintbrush.
    let saved_polygon = slot_id("paintbrush") - SlotId::try_from(["polygon", "star", "flare"].len()).unwrap();
    bar.last_used.set(saved_polygon, "star".into());
    assert_eq!(crate::custom_toolbars::shown_tool(&bar, "selection", &tools), Some("star"));
}

/// A fresh app with a document `width` by `height` points.
fn app_with(width: u32, height: u32) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": width, "height": height})).unwrap();
    app
}

/// A context that makes screen-reader nodes, set up as the app runs.
fn reader() -> egui::Context {
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    ctx
}

/// One whole app frame in a window 1200 points wide and `height` tall; returns the screen-reader nodes.
fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, events: Vec<Event>, height: f32) -> Vec<Node> {
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, height)));
    let mut out = crate::testing::app_frame(app, ctx, egui::RawInput { time: Some(time), events, screen_rect, ..Default::default() });
    out.platform_output.accesskit_update.take().map(|update| update.nodes.into_iter().map(|(_, node)| node).collect()).unwrap_or_default()
}

/// Three frames from `t0`, enough for the dock to measure; returns the last one's nodes.
fn settled(app: &mut VectorcraftApp, ctx: &egui::Context, t0: f64, height: f32) -> Vec<Node> {
    frame(app, ctx, t0, vec![], height);
    frame(app, ctx, t0 + 0.05, vec![], height);
    frame(app, ctx, t0 + 0.1, vec![], height)
}

/// A click at `at`, then a settled frame; returns that frame's nodes.
fn click(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, at: Pos2, height: f32) -> Vec<Node> {
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(app, ctx, time, vec![Event::PointerMoved(at), button(true)], height);
    frame(app, ctx, time + 0.05, vec![button(false)], height);
    frame(app, ctx, time + 0.1, vec![], height)
}

/// One frame of the canvas alone over the view's rect: a fit or zoom a command asked for waits for the canvas (a view
/// request, canvas-w10 note 3).
fn canvas_pass(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window");
    let screen_rect = app.view().map(|v| v.rect);
    crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, crate::canvas::show);
}

/// Where a screen-reader node is drawn.
fn bounds(node: &Node) -> Option<egui::Rect> {
    let b = node.bounds()?;
    Some(egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
}

/// Where the node named `label` is drawn.
fn named_rect(nodes: &[Node], label: &str) -> egui::Rect {
    nodes.iter().find(|n| n.label() == Some(label)).and_then(bounds).unwrap_or_else(|| panic!("{label} is drawn"))
}

/// The name of `tool`'s button: the rail names a tool by its label (its shortcut is in its tip).
fn button_name(tool: &ToolInfo) -> String {
    tl!(tool.label).to_string()
}

/// Where the button of `tool` is drawn, found by its name among the rail's tool buttons.
fn tool_rect(nodes: &[Node], tool: &str) -> egui::Rect {
    let name = tool_info(tool).map(button_name).unwrap_or_default();
    nodes.iter().find(|n| n.toggled().is_some() && n.label() == Some(name.as_str())).and_then(bounds).unwrap_or_else(|| panic!("{name} is drawn"))
}

/// The rects of the Tools rail's tool buttons, top to bottom then left to right.
fn cells(app: &VectorcraftApp, nodes: &[Node]) -> Vec<egui::Rect> {
    let names: Vec<String> = slots(app).iter().flat_map(|(_, tools)| tools.iter()).filter_map(|id| tool_info(id).map(button_name)).collect();
    let mut found: Vec<egui::Rect> = nodes
        .iter()
        .filter(|n| n.role() == Role::Button && n.toggled().is_some() && n.label().is_some_and(|l| names.iter().any(|name| name == l)))
        .filter_map(bounds)
        .collect();
    found.sort_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())));
    found
}

/// Whether a control still has a visible area after clipping.
fn shown(r: &egui::Rect) -> bool {
    r.width() > 0.0 && r.height() > 0.0
}

use crate::testing::windowed;

/// The open tool-options dialog: its id and the fields automation reads.
fn tool_dialog(app: &VectorcraftApp) -> Option<(DialogId, serde_json::Value)> {
    app.dialogs()?.with(|host| host.open_dialogs().pop()).map(|d| (d.id, d.fields.unwrap_or_default()))
}

/// The field `key` of the open tool-options dialog.
fn field(app: &VectorcraftApp, key: &str) -> Option<serde_json::Value> {
    tool_dialog(app)?.1.get(key).cloned()
}

/// Types `value` into the field `key` of the open tool-options dialog; a value the dialog refuses fails the test.
fn set_field(app: &VectorcraftApp, key: &str, value: serde_json::Value) {
    let (id, _) = tool_dialog(app).expect("the dialog is open");
    let ctx = app.ui_ctx.clone().expect("a window");
    app.dialogs().expect("a window").with(|host| host.set_json_field(&ctx, id, key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Answers the open tool-options dialog with OK or Cancel; the frame's pump takes the answer. A held OK files the
/// answer for the pump and the dialog closes once the pump accepted it.
fn answer(app: &mut VectorcraftApp, ok: bool) {
    let (id, _) = tool_dialog(app).expect("the dialog is open");
    let ctx = app.ui_ctx.clone().expect("a window");
    if ok {
        crate::tests::picks::answer_dialog(app, id, &[], true);
    } else {
        app.dialogs().expect("a window").with(|host| host.cancel_by_id(&ctx, id));
        crate::dialogs::host::pump(app, &ctx);
    }
    assert!(tool_dialog(app).is_none_or(|(open, _)| open != id), "the dialog took the answer");
}

/// Shift+Tab hides the panels and leaves the Tools panel, and a second Shift+Tab shows them again.
#[test]
fn shift_tab_hides_the_panels_and_keeps_the_tools() {
    let mut app = app_with(300, 200);
    let ctx = reader();
    let properties = |nodes: &[Node]| nodes.iter().any(|n| n.role() == Role::Tab && n.label().is_some_and(|l| l.eq_ignore_ascii_case("properties")));
    let shift = egui::Modifiers::SHIFT;
    let key = |pressed| Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: shift };
    let nodes = settled(&mut app, &ctx, 0.0, 800.0);
    assert!(properties(&nodes), "the Properties panel shows at first");
    for (k, hidden) in [true, false].into_iter().enumerate() {
        let t = 1.0 + k as f64;
        frame(&mut app, &ctx, t, vec![Event::ModifiersChanged(shift), key(true)], 800.0);
        frame(&mut app, &ctx, t + 0.05, vec![key(false), Event::ModifiersChanged(egui::Modifiers::NONE)], 800.0);
        let nodes = settled(&mut app, &ctx, t + 0.1, 800.0);
        assert_eq!(properties(&nodes), !hidden, "Shift+Tab {}", if hidden { "hides the panels" } else { "shows them again" });
        assert_eq!(crate::panel_docking::panels_shown(&app), !hidden);
        assert!(!crate::panel_docking::tab_hidden(&app), "Shift+Tab is not Tab's hide");
        tool_rect(&nodes, "selection");
    }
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

/// A double-click on a tool's button opens what `open_options` opens: the artboard's, a graph's and the tools' dialogs
/// (each with what it needs selected), the view fits for Hand and Zoom, and a tool without options refuses.
#[test]
fn tools_open_their_options() {
    let mut app = windowed(app_with(300, 200));
    let kind = |app: &mut VectorcraftApp, tool: &str| open_options(app, tool).unwrap()["dialog"].clone();
    // Without the Artboard tool, the window's artboard; with it, its active artboard.
    assert_eq!(kind(&mut app, "artboard"), "artboardOptions");
    app.run("artboard.new", json!({"x": 400, "y": 0, "width": 100, "height": 50})).unwrap();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.run("tool.setOption", json!({"key": "active", "value": 1})).unwrap();
    assert_eq!(kind(&mut app, "artboard"), "artboardOptions");
    // Graph Type needs a selected graph.
    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(open_options(&mut app, "pieGraph").is_err());
    app.run("graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 200, "height": 150})).unwrap();
    assert_eq!(kind(&mut app, "pieGraph"), "graphType");
    // Nothing selected: the transform and selection tools refuse, as their menu items are disabled.
    app.run("select.set", json!({"ids": []})).unwrap();
    for tool in ["rotate", "scale", "reflect", "shear", "selection", "directSelection", "groupSelection", "sharedPoints"] {
        assert_eq!(open_options(&mut app, tool), Err("nothing selected".into()), "{tool}");
    }
    assert!(open_options(&mut app, "lasso").is_err(), "a tool without options");
    // Hand fits the active artboard in the window, Zoom goes to 100%. The Artboard tool made the second active above:
    // the first is the active one again.
    crate::panels::artboards::select(&mut app, 0);
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(660.0, 460.0));
    app.run("view.setZoom", json!({"zoom": 333, "center": [10, 10]})).unwrap();
    open_options(&mut app, "hand").unwrap();
    canvas_pass(&mut app);
    let v = *app.view().unwrap();
    assert_eq!((v.center.x, v.center.y, v.zoom), (150.0, 100.0, 2.0));
    open_options(&mut app, "zoom").unwrap();
    canvas_pass(&mut app);
    assert_eq!(app.view().unwrap().zoom, crate::state::zoom_baseline(app.print_ppi()));
    // With an object selected, the transform tools open their dialogs and the selection tools open Move.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    for (tool, dialog) in [
        ("rotate", "rotate"),
        ("scale", "scale"),
        ("reflect", "reflect"),
        ("shear", "shear"),
        ("selection", "move"),
        ("directSelection", "move"),
        ("groupSelection", "move"),
    ] {
        assert_eq!(kind(&mut app, tool), dialog, "{tool}");
    }
    // Line, arc and the grids open their tool options; the eyedropper its options.
    for tool in ["lineSegment", "arc", "rectangularGrid", "polarGrid", "eyedropper"] {
        open_options(&mut app, tool).unwrap_or_else(|e| panic!("{tool}: {e}"));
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

#[test]
fn select_by_path_opens_options_dialog_on_options_and_enter_and_has_help_bar_hint() {
    let mut app = app_with(600, 400);
    let ctx = crate::testing::ui_context();
    settled(&mut app, &ctx, 0.1, 400.0);
    app.select_tool(vectorcraft_tools::select_by_path::ID);
    assert_eq!(
        app.session.tool_options_of(vectorcraft_tools::select_by_path::ID)[vectorcraft_tools::select_by_path::IGNORE_FILL_AREAS],
        json!(false)
    );

    let opened = open_options(&mut app, vectorcraft_tools::select_by_path::ID).unwrap();
    assert_eq!(opened["dialog"], json!(crate::dialogs::select_by_path_options::KIND));
    assert_eq!(
        app.dialogs().unwrap().with(|h| h.open_dialogs().last().and_then(|d| d.key.clone())),
        Some(crate::dialogs::select_by_path_options::KIND.to_string())
    );

    // Closing the dialog and pressing Enter while Select by Path Tool is active opens it again.
    let id = app.dialogs().unwrap().with(|h| h.open_dialogs().last().map(|d| d.id)).unwrap();
    app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
    settled(&mut app, &ctx, 0.3, 400.0);
    assert!(app.dialogs().unwrap().with(|h| h.open_dialogs().is_empty()), "closing the dialog clears it");
    let view = app.view_info();
    assert!(crate::canvas::tool_enter(&mut app, Mods::default(), view));
    assert_eq!(
        app.dialogs().unwrap().with(|h| h.open_dialogs().last().and_then(|d| d.key.clone())),
        Some(crate::dialogs::select_by_path_options::KIND.to_string()),
        "Enter while Select by Path Tool is active opens its options dialog"
    );

    // Toggling the option via tool.setOption updates the tool's option and persists across tool switches.
    app.run(
        "tool.setOption",
        json!({ "tool": vectorcraft_tools::select_by_path::ID, "key": vectorcraft_tools::select_by_path::IGNORE_FILL_AREAS, "value": true }),
    )
    .unwrap();
    app.select_tool("selection");
    app.select_tool(vectorcraft_tools::select_by_path::ID);
    assert_eq!(
        app.session.tool_options_of(vectorcraft_tools::select_by_path::ID)[vectorcraft_tools::select_by_path::IGNORE_FILL_AREAS],
        json!(true),
        "ignoreFillAreas persists across tool switches"
    );

    let hint: String = crate::chrome::tool_hint(vectorcraft_tools::select_by_path::ID, false).unwrap().into_iter().map(|(s, _)| s).collect();
    assert!(
        hint.starts_with("Drag across objects to select")
            && hint.contains("Click to select one")
            && hint.contains("Shift+Drag to toggle")
            && hint.contains("Alt+Drag to remove")
            && hint.contains("Alt+Shift+Drag to add")
            && hint.ends_with("Escape cancels"),
        "{hint}"
    );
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

/// Under Home, a double click on Rotate View reports why its options refuse; a double click on a tool without options
/// leaves the status line as it was.
#[test]
fn double_clicking_rotate_view_under_home_reports_the_refusal() {
    let mut app = app_with(600, 400);
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    app.select_tool("rotateView");
    app.run("view.rotate", json!({"angle": 30})).unwrap();
    app.run("app.home", json!({})).unwrap();
    let ctx = reader();
    let at = tool_rect(&settled(&mut app, &ctx, 0.0, 2000.0), "rotateView").center();
    let rotation = app.view().unwrap().rotation;
    click(&mut app, &ctx, 1.0, at, 2000.0);
    assert_ne!(app.ui.status, super::UNDER_HOME, "a single click only selects the tool");
    click(&mut app, &ctx, 1.15, at, 2000.0);
    assert_eq!(app.ui.status, super::UNDER_HOME);
    assert_eq!(app.view().unwrap().rotation, rotation);

    let at = tool_rect(&settled(&mut app, &ctx, 3.0, 2000.0), "rectangle").center();
    app.ui.status = "unchanged".into();
    click(&mut app, &ctx, 4.0, at, 2000.0);
    click(&mut app, &ctx, 4.15, at, 2000.0);
    assert_eq!(app.ui.status, "unchanged", "a tool without options stays silent");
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
        let e = open_options(&mut app, tool).unwrap_err();
        assert!(e.contains("`type.pathOptions`: no text objects selected"), "{tool}: {e}");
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

/// In two columns the Fill and Stroke pair takes the width of the column of tools, as the Color, Gradient and None chips
/// under it do, with Compact Tools off and on and at UI scales 1 and 2: its wells grow in proportion from one column,
/// its Swap and Default buttons stay at their own size at its two ends, and a click on the Stroke well past the room one
/// column has for it brings Stroke forward.
#[test]
fn the_fill_and_stroke_pair_takes_the_width_of_a_two_column_rail() {
    let height = 2000.0;
    for (scale, compact) in [(1.0, false), (1.0, true), (2.0, false), (2.0, true)] {
        let case = format!("scale {scale}, compact {compact}");
        let mut app = app_with(200, 200);
        let ctx = reader();
        app.session.prefs.ui_scaling = scale;
        app.run("window.toolbarCompact", json!({ "on": compact })).unwrap();
        app.run("window.toolbarColumns", json!({ "double": false })).unwrap();
        let one = settled(&mut app, &ctx, 0.0, height);
        app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
        let two = settled(&mut app, &ctx, 10.0, height);
        let names = crate::panels::proxy_names(&ctx);
        let tools = cells(&app, &two).into_iter().reduce(egui::Rect::union).expect("the rail shows tools");
        // Whole-point chip widths can leave a gap of up to one point per chip at the end of the row.
        let slack = 3.0;
        for (what, first, last) in [("the pair", "Fill and Stroke", "Fill and Stroke"), ("the chips", "Color (, or Shift+,)", "None (/)")] {
            let (first, last) = (named_rect(&two, first), named_rect(&two, last));
            assert!(
                (first.left() - tools.left()).abs() < 0.5 && last.right() <= tools.right() + 0.5 && last.right() > tools.right() - slack,
                "{case}: {what} from {first:?} to {last:?} takes the width of {tools:?}"
            );
        }
        let pair = named_rect(&two, "Fill and Stroke");
        let [default, swap] = [&names[3], &names[2]].map(|label| named_rect(&two, label));
        assert!(default.left() < pair.center().x && swap.right() > pair.right() - 0.5, "{case}: {default:?} and {swap:?} at the ends of {pair:?}");
        assert!((default.left() - pair.left()).abs() < 0.5, "{case}: {default:?} aligns with the left edge of {pair:?}");
        assert!((swap.right() - pair.right()).abs() < 0.5, "{case}: {swap:?} aligns with the right edge of {pair:?}");
        let well = |nodes: &[Node], label: &str| {
            let name = &names[usize::from(label == "Stroke")];
            let node = nodes.iter().find(|n| n.role() == Role::RadioButton && n.label() == Some(name.as_str()));
            node.and_then(bounds).unwrap_or_else(|| panic!("{case}: the {label} well is drawn"))
        };
        for label in ["Fill", "Stroke"] {
            assert!(well(&two, label).width() > well(&one, label).width(), "{case}: the {label} well grows");
            assert!(pair.expand(0.5).contains_rect(well(&two, label)), "{case}: the {label} well is inside {pair:?}");
            let (narrow, wide) = (well(&one, label), well(&two, label));
            assert!(shown(&narrow) && shown(&wide), "{case}: the {label} well is shown in both layouts");
            assert!(
                (wide.height() - narrow.height() * wide.width() / narrow.width()).abs() < 0.5,
                "{case}: the {label} well keeps its proportions from {narrow:?} to {wide:?}"
            );
        }
        // Stroke's offset from Fill grows with the wells.
        let offset = |nodes: &[Node]| (well(nodes, "Stroke").min - well(nodes, "Fill").min) / well(nodes, "Fill").width();
        assert!((offset(&two) - offset(&one)).length() < 0.05, "{case}: Stroke's offset from Fill keeps its proportion");
        let grown = well(&two, "Fill").width() / well(&one, "Fill").width();
        let narrow_pair = named_rect(&one, "Fill and Stroke");
        let narrow_left_inset = well(&one, "Fill").left() - narrow_pair.left();
        let wide_left_inset = well(&two, "Fill").left() - pair.left();
        let narrow_right_inset = narrow_pair.right() - well(&one, "Stroke").right();
        let wide_right_inset = pair.right() - well(&two, "Stroke").right();
        assert!(
            wide_left_inset <= narrow_left_inset * grown + 0.5,
            "{case}: Fill's left inset grows from {narrow_left_inset} to {wide_left_inset} with {grown}x well growth"
        );
        assert!(
            wide_right_inset <= narrow_right_inset * grown + 0.5,
            "{case}: Stroke's right inset grows from {narrow_right_inset} to {wide_right_inset} with {grown}x well growth"
        );
        // Default and Swap stop at their own size while the wells grow on.
        assert!((default.size() - swap.size()).length() < 0.5, "{case}: {default:?} and {swap:?} are the same size");
        for (label, wide) in [(&names[3], default), (&names[2], swap)] {
            let narrow = named_rect(&one, label);
            assert!(shown(&narrow) && shown(&wide), "{case}: {label} is shown in both layouts");
            assert!(
                wide.width() > narrow.width() - 0.5 && wide.width() < narrow.width() * grown,
                "{case}: {label} does not grow with the wells ({grown}x): {narrow:?} to {wide:?}"
            );
        }
        let modes = named_rect(&two, "Draw Normal (Shift+D)");
        let chips = named_rect(&two, "None (/)");
        assert!(pair.bottom() <= chips.top() && chips.bottom() <= modes.top(), "{case}: the pair, the chips and the modes are apart");
        // The rail counts the grown pair in its height, so the last row of its footer shows whole.
        let (screen, edit) = (named_rect(&two, "Change Screen Mode (F)"), named_rect(&two, "Edit Toolbar"));
        assert!(shown(&screen) && shown(&edit), "{case}: {screen:?} and {edit:?} are shown whole");
        assert!((edit.height() - screen.height()).abs() < 0.5 && screen.bottom() <= edit.top(), "{case}: {edit:?} shows whole under {screen:?}");
        assert!(app.session.fill_active, "{case}: Fill starts in front");
        let narrow = narrow_pair.width();
        let at = well(&two, "Stroke").right_bottom() - egui::vec2(2.0, 2.0);
        assert!(at.x > pair.left() + narrow, "{case}: {at:?} is past the width of the one-column pair");
        click(&mut app, &ctx, 20.0, at, height);
        assert!(!app.session.fill_active, "{case}: the click brings Stroke forward");
        // A panel's pair with room to spare draws the buttons at their own size.
        let room = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 600.0))), ..Default::default() };
        let mut out = crate::testing::part_frame(&mut app, &ctx, room, crate::panels::proxy);
        let roomy: Vec<Node> = out.platform_output.accesskit_update.take().expect("nodes").nodes.into_iter().map(|(_, node)| node).collect();
        let own = named_rect(&roomy, &names[3]).size();
        assert!(
            (default.size() - own).length() < 0.5 && (swap.size() - own).length() < 0.5,
            "{case}: Default and Swap are at their own size {own:?} in two columns: {default:?}, {swap:?}"
        );
    }
}

/// The Fill and Stroke pair of a panel (Color Wheel, Gradient, Swatches) keeps its own size in a panel far wider than it.
#[test]
fn a_panels_fill_and_stroke_pair_does_not_grow_with_the_panel() {
    let sizes = [200.0, 400.0].map(|width| {
        let mut app = app_with(200, 200);
        let ctx = reader();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 600.0))), ..Default::default() };
        let mut out = crate::testing::part_frame(&mut app, &ctx, input, crate::panels::proxy);
        let nodes: Vec<Node> = out.platform_output.accesskit_update.take().expect("nodes").nodes.into_iter().map(|(_, node)| node).collect();
        named_rect(&nodes, "Fill and Stroke").size()
    });
    assert_eq!(sizes[0], sizes[1], "the same pair in a panel twice as wide");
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

/// The Tools group of `first`'s strip panel, with the rect of its floating window.
fn strip_rect(app: &VectorcraftApp, first: &str) -> Option<egui::Rect> {
    crate::panel_docking::layout_of(&app.ui).location(&strip_id(&Owner::Tools, first)).ok()?.floating
}

#[test]
fn showing_tools_keeps_an_already_open_strip_floating() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let owner = Owner::Tools;
    let strip = strip_id(&owner, "circle");
    app.run("window.floatTools", json!({"tool": "circle", "floating": true})).unwrap();
    app.run("window.panel.dock", json!({"panel": strip, "side": "start"})).unwrap();
    app.run("window.panel.float", json!({"panel": strip})).unwrap();
    app.ui.strips_hidden_with.insert(owner.panel(), vec![strip]);
    let rect = strip_rect(&app, "circle").expect("the Circle strip floats before Tools is shown");

    strips_follow(&mut app, &owner, true);

    assert_eq!(strip_rect(&app, "circle"), Some(rect));
    assert!(!app.ui.strips_hidden_with.contains_key(&owner.panel()));
}

/// A strip hidden with the Tools panel stays closed when Tools shows again after its group has gone: the Basic
/// toolbar's Type group starts with Area Type, and no group of the Advanced toolbar does.
#[test]
fn showing_tools_leaves_closed_a_strip_whose_group_has_gone() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let strip = strip_id(&Owner::Tools, "areaType");
    let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
    assert_eq!(app.run("window.floatTools", json!({"tool": "areaType", "floating": true})).unwrap(), json!(true));
    assert!(open(&app));
    set_shown(&mut app, false);
    assert!(!open(&app) && !super::shown(&app.ui));
    app.run("window.toolbarAdvanced", json!({"advanced": true})).unwrap();

    set_shown(&mut app, true);

    assert!(super::shown(&app.ui));
    assert!(!open(&app), "the Area Type strip has no group in the Advanced toolbar and stays closed");
    assert!(!app.ui.strips_hidden_with.contains_key(TOOLS));
}

/// A strip hidden with the Tools panel whose group Edit Toolbar left with one tool still opens when Tools shows again.
#[test]
fn showing_tools_reopens_a_one_tool_strip() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let owner = Owner::Tools;
    let strip = strip_id(&owner, "ellipse");
    let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
    app.ui.toolbar_edits = serde_json::from_value(json!({
        "version": 0,
        "basic": [{"name": "Shapes", "slots": [["ellipse", "star"], ["circle", "curvatureCircle"]]}],
        "advanced": [{"slots": [["circle", "curvatureCircle"]]}],
    }))
    .unwrap();
    app.run("window.floatTools", json!({"tool": "ellipse", "floating": true})).unwrap();
    app.run("toolbar.removeTool", json!({"tool": "star"})).unwrap();
    assert_eq!(strip_tools(&app, &owner, "ellipse"), vec!["ellipse"]);
    assert!(open(&app));
    assert_eq!(app.run("window.toolbar", json!({})).unwrap(), json!(false));
    assert!(!open(&app) && !super::shown(&app.ui));

    assert_eq!(app.run("window.toolbar", json!({})).unwrap(), json!(true));

    assert!(super::shown(&app.ui));
    assert!(open(&app), "the one-tool Ellipse strip reopens with Tools");
}

/// A strip hidden with a toolbar made with New Toolbar stays closed when the toolbar shows again after its group was
/// taken out of the toolbar, or was left holding its first tool alone.
#[test]
fn showing_a_toolbar_leaves_closed_a_strip_whose_group_has_gone() {
    for (case, removed) in [("group removed", json!({"tool": "pen", "group": true})), ("Pen left alone", json!({"tool": "curvature"}))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
        let owner = Owner::Toolbar(crate::custom_toolbars::find(&app.ui, "Mine").expect("the toolbar Mine").id);
        let strip = strip_id(&owner, "pen");
        let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
        assert_eq!(app.run("window.floatTools", json!({"tool": "pen", "floating": true, "toolbar": "Mine"})).unwrap(), json!(true));
        assert!(open(&app), "{case}");
        assert_eq!(app.run("window.toolbar.custom", json!({"name": "Mine", "show": false})).unwrap(), json!(false));
        assert!(!open(&app), "{case}");
        let mut removed = removed;
        removed["toolbar"] = json!("Mine");
        app.run("toolbar.removeTool", removed).unwrap();

        assert_eq!(app.run("window.toolbar.custom", json!({"name": "Mine", "show": true})).unwrap(), json!(true));

        assert!(!open(&app), "{case}: the toolbar no longer holds the Pen group, so its strip stays closed");
        assert!(!app.ui.strips_hidden_with.contains_key(&owner.panel()), "{case}");
    }
}

/// A strip that Edit Toolbar left with one tool on the Tools panel stays open, and `strips` and `is_floating` report
/// it as floating.
#[test]
fn a_one_tool_tools_strip_counts_as_floating() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let strip = strip_id(&Owner::Tools, "ellipse");
    app.ui.toolbar_edits = serde_json::from_value(json!({
        "version": 0,
        "basic": [{"name": "Shapes", "slots": [["ellipse", "star"], ["circle", "curvatureCircle"]]}],
        "advanced": [{"slots": [["circle", "curvatureCircle"]]}],
    }))
    .unwrap();
    app.run("window.floatTools", json!({"tool": "ellipse", "floating": true})).unwrap();

    app.run("toolbar.removeTool", json!({"tool": "star"})).unwrap();

    assert!(crate::panel_docking::layout_of(&app.ui).contains(&strip));
    assert!(strips(&app, None).contains(&vec!["ellipse"]), "the one-tool Ellipse strip is listed");
    assert!(is_floating(&app, None, "ellipse"), "the one-tool Ellipse strip floats");
}

/// `window.floatTools` puts back a strip that Edit Toolbar left with one tool on the Tools panel, by `floating: false`
/// or by a toggle, and does not tear the one-tool group off again.
#[test]
fn window_float_tools_puts_back_a_one_tool_tools_strip() {
    for close in [json!({"tool": "ellipse", "floating": false}), json!({"tool": "ellipse"})] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let strip = strip_id(&Owner::Tools, "ellipse");
        app.ui.toolbar_edits = serde_json::from_value(json!({
            "version": 0,
            "basic": [{"name": "Shapes", "slots": [["ellipse", "star"], ["circle", "curvatureCircle"]]}],
            "advanced": [{"slots": [["circle", "curvatureCircle"]]}],
        }))
        .unwrap();
        let float = json!({"tool": "ellipse", "floating": true});
        app.run("window.floatTools", float.clone()).unwrap();
        app.run("toolbar.removeTool", json!({"tool": "star"})).unwrap();

        assert_eq!(app.run("window.floatTools", float.clone()).unwrap(), json!(true));
        assert!(crate::panel_docking::layout_of(&app.ui).contains(&strip));
        assert_eq!(app.run("window.floatTools", close).unwrap(), json!(false));
        assert!(!crate::panel_docking::layout_of(&app.ui).contains(&strip));
        assert!(app.run("window.floatTools", float).is_err());
        assert!(app.run("window.floatTools", json!({"tool": "ellipse"})).is_err());
    }
}

/// An open strip torn off a toolbar made with New Toolbar closes when an edit takes its group out of the toolbar or
/// leaves the group holding its first tool alone.
#[test]
fn an_open_toolbar_strip_closes_when_its_group_has_gone() {
    for (case, removed) in [("group removed", json!({"tool": "pen", "group": true})), ("Pen left alone", json!({"tool": "curvature"}))] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "pen", "toolbar": "Mine"})).unwrap();
        app.run("toolbar.addTool", json!({"tool": "curvature", "toolbar": "Mine", "slot": 0, "place": "group"})).unwrap();
        let owner = Owner::Toolbar(crate::custom_toolbars::find(&app.ui, "Mine").expect("the toolbar Mine").id);
        let strip = strip_id(&owner, "pen");
        let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
        assert_eq!(app.run("window.floatTools", json!({"tool": "pen", "floating": true, "toolbar": "Mine"})).unwrap(), json!(true));
        assert!(open(&app), "{case}");
        let mut removed = removed;
        removed["toolbar"] = json!("Mine");

        app.run("toolbar.removeTool", removed).unwrap();

        assert!(!open(&app), "{case}: the toolbar no longer holds the Pen group, so its strip closes");
    }
}

/// An open strip torn off the Tools panel closes when an Edit Toolbar edit leaves no group led by its first tool: the
/// tool removed, its group removed, or the tool moved into another group. An edit that keeps the group's first tool
/// keeps the strip.
#[test]
fn an_open_tools_strip_closes_when_an_edit_takes_its_group_away() {
    let cases = [
        ("Pen removed", json!({"tool": "pen"}), "toolbar.removeTool"),
        ("group removed", json!({"tool": "pen", "group": true}), "toolbar.removeTool"),
        ("Pen moved into the Selection group", json!({"tool": "pen", "slot": 0, "place": "group"}), "toolbar.addTool"),
    ];
    for (case, params, id) in cases {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let strip = strip_id(&Owner::Tools, "pen");
        let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&strip);
        assert_eq!(app.run("window.floatTools", json!({"tool": "pen", "floating": true})).unwrap(), json!(true));
        app.run("toolbar.removeTool", json!({"tool": "addAnchor"})).unwrap();
        assert!(open(&app), "{case}: Pen still leads its group, so its strip stays");

        app.run(id, params).unwrap();

        assert!(!open(&app), "{case}: no group of the toolbar starts with Pen, so its strip closes");
        assert!(!is_floating(&app, None, "pen"), "{case}");
    }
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

/// `toolbar.reset` on the Tools panel closes an open strip whose group the toolbar as it ships does not have, and keeps
/// one whose group it has.
#[test]
fn resetting_the_tools_panel_closes_a_strip_whose_group_has_gone() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let (star, pen) = (strip_id(&Owner::Tools, "star"), strip_id(&Owner::Tools, "pen"));
    let open = |app: &VectorcraftApp, strip: &String| crate::panel_docking::layout_of(&app.ui).contains(strip);
    app.run("toolbar.addTool", json!({"tool": "star", "slot": 0, "place": "after"})).unwrap();
    app.run("toolbar.addTool", json!({"tool": "spiral", "slot": 1, "place": "group"})).unwrap();
    app.run("window.floatTools", json!({"tool": "star", "floating": true})).unwrap();
    app.run("window.floatTools", json!({"tool": "pen", "floating": true})).unwrap();
    assert!(open(&app, &star) && open(&app, &pen));

    app.run("toolbar.reset", json!({})).unwrap();

    assert!(!open(&app, &star), "the Basic toolbar as it ships has no group led by Star");
    assert!(open(&app, &pen), "the Basic toolbar as it ships keeps the Pen group");
}

/// An Edit Toolbar command that leaves the Tools panel's toolbar as it was (a tool that isn't in it removed, a reset
/// of the toolbar as it ships) keeps an open strip, even one whose group the toolbar does not have, as a restored
/// workspace can leave.
#[test]
fn an_edit_that_changes_nothing_keeps_the_open_tools_strips() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let star = strip_id(&Owner::Tools, "star");
    let open = |app: &VectorcraftApp| crate::panel_docking::layout_of(&app.ui).contains(&star);
    let toolbar = |slots: serde_json::Value| serde_json::from_value(json!([{"name": "Shapes", "slots": slots}])).unwrap();
    app.ui.toolbar_edits.basic = Some(toolbar(json!([["star", "spiral"], ["ellipse"]])));
    app.run("window.floatTools", json!({"tool": "star", "floating": true})).unwrap();
    assert!(open(&app));
    // The toolbar changes without a command, as switching to a workspace that floats the strip leaves it.
    app.ui.toolbar_edits.basic = None;

    app.run("toolbar.reset", json!({})).unwrap();

    assert!(open(&app), "the toolbar already ships as it is, so the reset keeps the Star strip");
    app.ui.toolbar_edits.basic = Some(toolbar(json!([["ellipse"]])));

    app.run("toolbar.removeTool", json!({"tool": "star"})).unwrap();

    assert!(open(&app), "Star isn't in the toolbar, so removing it keeps the Star strip");

    app.run("toolbar.removeTool", json!({"tool": "ellipse"})).unwrap();

    assert!(!open(&app), "removing Ellipse changes the toolbar, so the Star strip closes");
}

/// Switching the Tools panel to the Advanced toolbar, by its value or by a toggle, closes an open strip whose group
/// that toolbar does not have (Area Type), and keeps one whose group it has (Pen).
#[test]
fn switching_to_advanced_closes_a_strip_whose_group_has_gone() {
    for params in [json!({"advanced": true}), json!({})] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let (area, pen) = (strip_id(&Owner::Tools, "areaType"), strip_id(&Owner::Tools, "pen"));
        let open = |app: &VectorcraftApp, strip: &String| crate::panel_docking::layout_of(&app.ui).contains(strip);
        app.run("window.floatTools", json!({"tool": "areaType", "floating": true})).unwrap();
        app.run("window.floatTools", json!({"tool": "pen", "floating": true})).unwrap();
        assert!(open(&app, &area) && open(&app, &pen) && super::shown(&app.ui), "{params}");

        assert_eq!(app.run("window.toolbarAdvanced", params.clone()).unwrap(), json!(true));

        assert!(!open(&app, &area), "{params}: no group of the Advanced toolbar starts with Area Type");
        assert!(open(&app, &pen), "{params}: the Advanced toolbar's Pen group keeps its strip");
    }
}

#[test]
fn window_float_tools_floats_and_puts_back_a_group() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let check = |app: &VectorcraftApp| crate::menus::checked(app, "window.floatTools", &json!({"tool": "star"}));
    assert_eq!(app.run("window.floatTools", json!({"tool": "star"})).unwrap(), json!(true));
    // The Basic toolbar's Shapes group, named by its first tool.
    let rect = strip_rect(&app, "rectangle").expect("the Shapes strip floats");
    assert!(is_floating(&app, None, "rectangle") && check(&app) == Some(true));
    // Already floating: stays where it is.
    assert_eq!(app.run("window.floatTools", json!({"tool": "rectangle", "floating": true})).unwrap(), json!(true));
    assert_eq!(strip_rect(&app, "rectangle"), Some(rect));
    // Omitted toggles it back.
    assert_eq!(app.run("window.floatTools", json!({"tool": "star"})).unwrap(), json!(false));
    assert!(!is_floating(&app, None, "rectangle") && check(&app) == Some(false));
    assert_eq!(app.run("window.floatTools", json!({"tool": "pen", "floating": false})).unwrap(), json!(false));
    // A tool alone in its slot, an unknown tool, a missing tool, a bad flag: errors that change nothing.
    assert!(app.run("window.floatTools", json!({"tool": "polygon"})).is_err());
    assert!(app.run("window.floatTools", json!({"tool": "nope"})).is_err());
    assert!(app.run("window.floatTools", json!({})).is_err());
    assert!(app.run("window.floatTools", json!({"tool": "pen", "floating": "yes"})).is_err());
    assert!(strip_rect(&app, "rectangle").is_none() && !is_floating(&app, None, "pen"));
}

/// `window.floatTools` run before a view has been laid out (right after a document opens, or with none open) floats the
/// strip beside the docked Tools rail, not over it, and the strip stays clear of the rail once the frames are drawn.
#[test]
fn a_strip_floated_before_a_view_is_laid_out_opens_beside_the_tools_rail() {
    for (case, document) in [("document just opened", true), ("no document", false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        settled(&mut app, &ctx, 0.0, 900.0);
        if document {
            app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        }
        assert!(app.canvas_view().is_none(), "{case}: no view has been laid out yet");
        let rail = crate::panel_docking::column_rect(&app, TOOLS).unwrap_or_else(|| panic!("{case}: the Tools rail is docked"));
        app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
        let strip = strip_rect(&app, "pen").unwrap_or_else(|| panic!("{case}: the Pen strip floats"));
        assert!(strip.left() >= rail.right(), "{case}: the strip {strip:?} opens right of the rail {rail:?}");
        assert!((strip.top() - rail.top()).abs() <= f32::EPSILON, "{case}: the strip {strip:?} is level with the rail {rail:?}");
        settled(&mut app, &ctx, 1.0, 900.0);
        let rail = crate::panel_docking::column_rect(&app, TOOLS).unwrap_or_else(|| panic!("{case}: the Tools rail stays docked"));
        let strip = strip_rect(&app, "pen").unwrap_or_else(|| panic!("{case}: the Pen strip still floats"));
        assert!(!strip.intersects(rail), "{case}: the strip {strip:?} is clear of the rail {rail:?}");
    }
}

/// A floated group is a panel of the workspace's layout: a saved workspace brings it back, the built-in ones have none.
#[test]
fn workspaces_keep_floating_flyouts_and_reset_puts_them_back() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("window.floatTools", json!({"tool": "pen"})).unwrap();
    app.run("window.workspace.new", json!({"name": "Strips"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    assert!(!is_floating(&app, None, "pen"), "the built-in workspaces float none");
    app.run("window.workspace", json!({"name": "Strips"})).unwrap();
    assert!(is_floating(&app, None, "pen"));
}

/// General › Show Tool Cards: a tool's tool tip becomes a card with what it does and one line per action of its hint, the
/// modifier keys named for the platform; a tool has a card only with cards and tool tips on and a description.
#[test]
fn a_tool_card_shows_what_the_tool_does_and_what_its_keys_do() {
    let lines = card::lines("selection", false);
    let plain = |line: &Vec<(String, bool)>| line.iter().map(|(s, _)| s.as_str()).collect::<String>();
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(plain(&lines[0]), "Click the object to select");
    let shift = crate::keymap::chord_text("Shift+Click");
    assert_eq!(lines[1], vec![(shift.clone(), true), (" to select multiple objects".to_string(), false)]);
    assert!(plain(&lines[2]).ends_with(" the object to duplicate"), "{lines:?}");
    assert_eq!(lines[3][0], ("E".to_string(), true), "the key that switches the selection box's rule: {lines:?}");
    assert!(plain(&lines[3]).contains("selection box"), "{lines:?}");
    // A segment that runs on past a key keeps its pieces on one line.
    let warp = card::lines("warp", false);
    assert_eq!(warp.len(), 2, "{warp:?}");
    assert!(plain(&warp[1]).ends_with(" keeps its proportions)"), "{warp:?}");
    // The Zoom tool's card follows the animated zoom's hint.
    assert_ne!(card::lines("zoom", false), card::lines("zoom", true));

    let mut app = app_with(300, 300);
    assert!(!card::Cards::new(&app).has(&"selection".to_string()), "off by default");
    app.run("prefs.set", json!({"key": "showToolCards", "value": true})).unwrap();
    assert!(card::Cards::new(&app).has(&"selection".to_string()));
    assert_eq!(vectorcraft_tools::catalog::tool_description("lasso"), None);
    assert!(!card::Cards::new(&app).has(&"lasso".to_string()), "no description: the tool tip");
    app.run("prefs.set", json!({"key": "showToolTips", "value": false})).unwrap();
    assert!(!card::Cards::new(&app).has(&"selection".to_string()), "tool tips off: no card");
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

#[test]
fn the_rail_builds_its_slots_only_when_its_tool_groups_change() {
    let mut app = app_with(300, 300);
    let ctx = reader();
    settled(&mut app, &ctx, 0.0, 800.0);
    let built = || SLOT_BUILDS.with(|n| n.get());
    let before = built();
    frame(&mut app, &ctx, 0.2, vec![], 800.0);
    frame(&mut app, &ctx, 0.25, vec![], 800.0);
    assert_eq!(built() - before, 0, "frames with the same tool groups build no slots");
    let basic = rail_slots(&slots(&app)).len();
    app.run("window.toolbarAdvanced", json!({"advanced": true})).unwrap();
    let before = built();
    frame(&mut app, &ctx, 0.3, vec![], 800.0);
    let advanced = slots(&app).len();
    assert_ne!(advanced, basic);
    assert_eq!(built() - before, advanced, "the Advanced toolbar's slots are built once");
    let kept = app.dock_rt.rail_models.get(&Owner::Tools.panel()).map(|model| model.slots.len());
    assert_eq!(kept, Some(advanced), "the rail shows the Advanced toolbar's slots");
}

/// The real Tools dock column; distinguishes its footer Search from the app bar's Search.
fn review_8758_panel(app: &VectorcraftApp, ctx: &egui::Context) -> egui::Rect {
    let report = crate::panel_docking::inspect(app, ctx);
    let columns = report["columns"].as_array().expect("dock columns");
    let r = &columns.iter().find(|column| column["panel"] == "tools").expect("the Tools column")["rect"];
    egui::Rect::from_min_size(
        egui::pos2(r[0].as_f64().unwrap() as f32, r[1].as_f64().unwrap() as f32),
        egui::vec2(r[2].as_f64().unwrap() as f32, r[3].as_f64().unwrap() as f32),
    )
}

fn review_8758_button<'a>(app: &VectorcraftApp, ctx: &egui::Context, nodes: &'a [Node], label: &str) -> &'a Node {
    let panel = review_8758_panel(app, ctx);
    nodes
        .iter()
        .find(|n| n.role() == Role::Button && n.label() == Some(label) && bounds(n).is_some_and(|r| panel.contains_rect(r)))
        .unwrap_or_else(|| panic!("Tools footer button {label:?} is drawn"))
}

fn review_8758_query(nodes: &[Node]) -> &str {
    nodes
        .iter()
        .find(|n| n.role() == Role::TextInput && n.label() == Some("Search commands"))
        .and_then(Node::value)
        .expect("the native palette's query field")
}

fn review_8758_unchanged_content(app: &VectorcraftApp) -> Value {
    let st = app.session.active().unwrap();
    json!({"document": &*st.doc, "selection": format!("{:?}", st.selection),
        "undo": st.history.undo.len(), "redo": st.history.redo.len(), "slots": slots(app)})
}

/// Paint the native tooltip over whole app frames, keeping the same window and dock measurements.
fn review_8758_hovered_texts(app: &mut VectorcraftApp, ctx: &egui::Context, t0: f64, at: Pos2) -> Vec<String> {
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let mut shown = vec![];
    for i in 0..20 {
        let events = match i {
            0 => vec![Event::PointerGone],
            1 => vec![Event::PointerMoved(at)],
            _ => vec![],
        };
        let out = crate::testing::app_frame(
            app,
            ctx,
            egui::RawInput {
                time: Some(t0 + f64::from(i) * 0.1),
                events,
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 1400.0))),
                ..Default::default()
            },
        );
        out.shapes.iter().for_each(|shape| texts(&shape.shape, &mut shown));
    }
    shown
}

fn review_8758_edit_control(app: &mut VectorcraftApp, ctx: &egui::Context, nodes: &[Node]) {
    let edit = bounds(review_8758_button(app, ctx, nodes, "Edit Toolbar")).unwrap();
    let panel = review_8758_panel(app, ctx);
    let before = slots(app);
    let nodes = click(app, ctx, 1.0, edit.center(), 1400.0);
    assert!(app.ui.tools_drawer && app.ui.drawer_toolbar.is_none(), "Edit opens the Tools customization drawer");
    let drawer = nodes
        .iter()
        .find(|n| n.role() == Role::Dialog && n.label() == Some("Edit Toolbar"))
        .and_then(bounds)
        .expect("the native customization drawer is drawn");
    // Main anchors its native drawer to the rail's canvas side; the footer button remains its focus opener.
    assert!(
        drawer.left() >= panel.right() - 1.0 && drawer.top() < panel.bottom() && drawer.bottom() > panel.top(),
        "the customization drawer remains beside its Tools rail: {drawer:?}, {panel:?}"
    );
    assert!(nodes.iter().any(|n| n.label() == Some("All Tools")), "the customization list is present");
    assert_eq!(slots(app), before, "opening customization does not change tool membership");
    assert!(before.iter().any(|(_, tools)| tools.contains(&"rectangle")));
    app.run("toolbar.removeTool", json!({"tool": "rectangle"})).unwrap();
    assert!(!slots(app).iter().any(|(_, tools)| tools.contains(&"rectangle")), "customization still edits the toolbar");
    // Use the native close control, which returns focus to this footer's Edit button.
    let close = named_rect(&nodes, "Close");
    click(app, ctx, 2.0, close.center(), 1400.0);
    assert!(!app.ui.tools_drawer);
    let key = |pressed| Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(app, ctx, 2.2, vec![key(true), key(false)], 1400.0);
    settled(app, ctx, 2.3, 1400.0);
    assert!(app.ui.tools_drawer, "focus returns to Edit: Enter reopens its customization drawer");
    app.run("window.editToolbar", json!({})).unwrap();
    settled(app, ctx, 2.6, 1400.0);
}

fn review_8758_layout(double: bool) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with(300, 300);
    app.run("window.toolbarColumns", json!({"double": double})).unwrap();
    let ctx = reader();
    let nodes = settled(&mut app, &ctx, 0.0, 1400.0);
    review_8758_edit_control(&mut app, &ctx, &nodes);
    let nodes = settled(&mut app, &ctx, 3.0, 1400.0);
    let edit = bounds(review_8758_button(&app, &ctx, &nodes, "Edit Toolbar")).unwrap();
    let panel = review_8758_panel(&app, &ctx);
    if !double {
        assert!(panel.contains_rect(edit) && edit.bottom() <= 1400.0, "Edit Toolbar fits the actual Tools panel");
        assert!(
            !nodes
                .iter()
                .any(|n| n.role() == Role::Button && n.label() == Some("Search commands") && bounds(n).is_some_and(|r| panel.contains_rect(r))),
            "a one-column rail shows Edit Toolbar alone"
        );
        return;
    }
    let search = bounds(review_8758_button(&app, &ctx, &nodes, "Search commands")).unwrap();
    assert!(panel.contains_rect(search) && panel.contains_rect(edit), "both controls fit the actual Tools panel");
    assert!(search.bottom() <= 1400.0 && edit.bottom() <= 1400.0, "both controls fit the window");
    assert!(search.right() <= edit.left() && (search.center().y - edit.center().y).abs() < 0.01, "Search left of Edit on one row");
    let chord = crate::menus::shortcut_of(&app, "help.commandPalette").expect("the native Search command has its current shortcut");
    let expected = craft::ui::contract::tooltip::with_chord("Search commands, tools, panels and effects", &chord, crate::keymap::platform());
    let tips = review_8758_hovered_texts(&mut app, &ctx, 4.0, search.center());
    assert!(tips.iter().any(|tip| tip == &expected), "the native Search tooltip includes its command shortcut: {tips:?}");
    let before = review_8758_unchanged_content(&app);
    let tool = app.session.tool_id().to_string();
    click(&mut app, &ctx, 8.0, search.center(), 1400.0);
    let nodes = frame(&mut app, &ctx, 9.0, vec![Event::Text("old query".into())], 1400.0);
    assert_eq!(review_8758_query(&nodes), "old query", "the opened native search has keyboard focus");
    app.run("help.commandPalette", json!({})).unwrap();
    settled(&mut app, &ctx, 10.0, 1400.0);
    let nodes = click(&mut app, &ctx, 11.0, search.center(), 1400.0);
    assert!(app.ui.palette_open, "the actual footer button opens the existing command palette");
    assert!(review_8758_query(&nodes).is_empty(), "the native palette opens with a fresh query");
    let nodes = frame(&mut app, &ctx, 12.0, vec![Event::Text("focused".into())], 1400.0);
    assert_eq!(review_8758_query(&nodes), "focused", "reopening gives the search field keyboard focus");
    assert!(!app.ui.tools_drawer, "Search is distinct from Edit Toolbar");
    assert_eq!(review_8758_unchanged_content(&app), before, "Search changes no document, history, selection or toolbar membership");
    assert_eq!(app.session.tool_id(), tool);
}

#[test]
fn review_8758_toolbar_search_fits_beside_edit_and_opens_the_existing_palette() {
    for double in [true, false] {
        review_8758_layout(double);
    }
}

/// The default one-column rail in a window 1000 points tall: its footer ends with Edit Toolbar inside the rail's
/// visible area, so the button shows without scrolling the rail.
#[test]
fn one_column_rail_shows_edit_toolbar_in_a_1000_point_window() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with(300, 300);
    let ctx = reader();
    let nodes = settled(&mut app, &ctx, 0.0, 1000.0);
    let panel = review_8758_panel(&app, &ctx);
    let rail = nodes
        .iter()
        .find(|n| n.role() == Role::Toolbar && n.label() == Some("Tools") && bounds(n).is_some_and(|r| panel.contains_rect(r)))
        .and_then(bounds)
        .expect("the Tools rail is drawn");
    let edit = bounds(review_8758_button(&app, &ctx, &nodes, "Edit Toolbar")).unwrap();
    let screen_mode = named_rect(&nodes, "Change Screen Mode (F)");
    assert!(rail.contains_rect(edit), "Edit Toolbar shows inside the rail without scrolling: {edit:?} in {rail:?}");
    assert!(screen_mode.bottom() <= edit.top(), "Edit Toolbar stays the last control of the footer");
    assert!(
        !nodes.iter().any(|n| n.role() == Role::Button && n.label() == Some("Search commands") && bounds(n).is_some_and(|r| rail.intersects(r))),
        "one column leaves Search Commands to the title bar, the Help menu and its shortcut"
    );
    // Edit Toolbar still opens the Tools customization drawer.
    click(&mut app, &ctx, 1.0, edit.center(), 1000.0);
    assert!(app.ui.tools_drawer, "the footer's Edit Toolbar opens the customization drawer");
}

#[test]
fn review_8758_toolbar_search_accepts_a_tool_query_and_is_blocked_over_a_dialog() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with(300, 300);
    // The two-column rail, whose footer has Search.
    app.run("window.toolbarColumns", json!({"double": true})).unwrap();
    let ctx = reader();
    let nodes = settled(&mut app, &ctx, 0.0, 1400.0);
    let search = bounds(review_8758_button(&app, &ctx, &nodes, "Search commands")).unwrap();
    let before = review_8758_unchanged_content(&app);
    click(&mut app, &ctx, 0.2, search.center(), 1400.0);
    assert!(app.ui.palette_open);
    let nodes = frame(&mut app, &ctx, 0.4, vec![Event::Text("Scissors".into())], 1400.0);
    assert_eq!(review_8758_query(&nodes), "Scissors", "the actual focused query field receives typing");
    let nodes = settled(&mut app, &ctx, 0.5, 1400.0);
    // The settings of the tool are results too, below it.
    let tool = nodes
        .iter()
        .filter(|n| n.role() == Role::ListBoxOption && n.label().is_some_and(|label| label.starts_with("Scissors")))
        .min_by(|a, b| bounds(a).unwrap().top().total_cmp(&bounds(b).unwrap().top()))
        .expect("the native palette lists the matching Scissors tool");
    assert!(!tool.is_disabled());
    click(&mut app, &ctx, 0.7, bounds(tool).unwrap().center(), 1400.0);
    assert_eq!(app.session.tool_id(), "scissors", "activating the real result chooses the tool");
    assert!(!app.ui.palette_open, "a pick closes the palette");
    assert_eq!(app.ui.recent_commands.first().map(|command| command.key_text().into_owned()), Some("tool:scissors".to_string()));
    assert_eq!(review_8758_unchanged_content(&app), before, "choosing a tool changes no artwork/history or toolbar membership");

    // Current main owns query state inside CommandPalette and resets it on opening. A blocked footer press must not
    // open that component at all, invoke a command, steal focus or change the existing real dialog's fields.
    open_options(&mut app, "lineSegment").unwrap();
    let nodes = settled(&mut app, &ctx, 1.0, 1400.0);
    let dialog = tool_dialog(&app).expect("the real Tool Options dialog");
    let focus = craft::ui::runtime::focus::focused_rec(&ctx);
    let runs = app.run_count;
    let recent = app.ui.recent_commands.clone();
    let search = review_8758_button(&app, &ctx, &nodes, "Search commands");
    // The button keeps its look behind the dialog; `tests::dialog_backdrop` checks that screen readers do not reach the
    // toolbar there.
    click(&mut app, &ctx, 1.2, bounds(search).unwrap().center(), 1400.0);
    assert!(!app.ui.palette_open, "the blocked footer cannot open Search over a dialog");
    assert_eq!(app.run_count, runs, "the blocked footer does not invoke the palette command");
    assert_eq!(craft::ui::runtime::focus::focused_rec(&ctx), focus, "the existing modal keeps focus");
    assert_eq!(app.ui.recent_commands, recent);
    assert_eq!(tool_dialog(&app), Some(dialog));
    assert_eq!(review_8758_unchanged_content(&app), before);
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

/// The shapes a frame painted inside `button`, leaving out its own fill and edge, which span it.
fn painted_in(shapes: &[egui::Shape], button: egui::Rect) -> Vec<&egui::Shape> {
    shapes
        .iter()
        .filter(|shape| {
            let b = shape.visual_bounding_rect();
            b.is_positive() && button.expand(0.01).contains_rect(b) && !(b.width() > button.width() * 0.9 && b.height() > button.height() * 0.9)
        })
        .collect()
}

/// The square a button's glyph is painted in: the largest shape painted inside it.
fn glyph_square(shapes: &[egui::Shape], button: egui::Rect) -> egui::Rect {
    painted_in(shapes, button)
        .into_iter()
        .map(egui::Shape::visual_bounding_rect)
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap_or_else(|| panic!("a glyph is painted in {button:?}"))
}

/// Whether `glyph` is `side` points square.
fn square_of(glyph: egui::Rect, side: f32) -> bool {
    (glyph.width() - side).abs() < 0.01 && (glyph.height() - side).abs() < 0.01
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

/// An icon button inside the rail's scope draws the rail's glyph through the ribbon place, and one in the controls under
/// the tools keeps the standard place and the full `size.icon.lg` glyph. Fails if the ribbon look stops reaching the
/// rail's buttons.
#[test]
fn rail_scope_sets_the_ribbon_glyph_and_the_footer_puts_back_the_standard_place() {
    use craft::theme::Size;
    use craft::ui::runtime::env::RootEnv;
    use craft::ui::testing::Fixture;
    use std::cell::Cell;
    use std::rc::Rc;
    type Seen = (ControlPlace, u8, egui::Rect, ControlPlace, RibbonLook, egui::Rect, f32);
    let seen: Rc<Cell<Option<Seen>>> = Rc::new(Cell::new(None));
    let seen_in = Rc::clone(&seen);
    let mut fixture = Fixture::new(move |ui| {
        let lg = Env::of(ui).tokens.tokens().size.icon.lg;
        let found = with_rail_glyph(ui, RailDensity::Regular, |ui| {
            let place = Env::of(ui).get::<ControlPlace>();
            let small = Env::of(ui).get::<RibbonLook>().small;
            let rail = IconButton::new(IconId::new("more")).label("Rail").show(ui).response.rect;
            let (footer_place, footer_look, footer) = with_standard_place(ui, |ui| {
                let (place, look) = (Env::of(ui).get::<ControlPlace>(), Env::of(ui).get::<RibbonLook>());
                (place, look, IconButton::new(IconId::new("more")).label("Footer").show(ui).response.rect)
            });
            (place, small, rail, footer_place, footer_look, footer)
        });
        let (place, small, rail, footer_place, footer_look, footer) = found;
        seen_in.set(Some((place, small, rail, footer_place, footer_look, footer, lg)));
    });
    let mut root = RootEnv::new().density(Size::Compact);
    root.sizes = crate::theme::app_sizes();
    fixture.root(root).record_paint();
    fixture.frame(vec![]);
    let (place, small, rail, footer_place, footer_look, footer, lg) = seen.get().expect("the fixture drew a frame");
    assert_eq!(place, ControlPlace::Ribbon, "the rail's scope is a ribbon place");
    assert_eq!(f32::from(small), lg - 2.0, "the rail's glyph is two points under size.icon.lg ({lg})");
    assert_eq!(footer_place, ControlPlace::Standard, "the controls under the tools are in the standard place");
    assert_eq!(footer_look, RibbonLook::default(), "the controls under the tools have no ribbon look");
    let mut paint = fixture.take_paint().expect("the fixture recorded its paint");
    // The test reads the shapes; no renderer applies the textures.
    paint.textures_delta.clear();
    let shapes = crate::tests_labels::flat_painted_shapes(&paint.shapes);
    let rail_glyph = glyph_square(&shapes, rail);
    assert!(square_of(rail_glyph, lg - 2.0), "the rail's icon button draws a {} glyph: {rail_glyph:?}", lg - 2.0);
    let footer_glyph = glyph_square(&shapes, footer);
    assert!(!square_of(footer_glyph, lg - 2.0), "the footer's icon button keeps its own glyph: {footer_glyph:?}");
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

thread_local! {
    /// How many times this thread ran the rail's Color, Gradient and None chips ([`show_color_chips`]).
    pub(super) static CHIP_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many times this thread ran the rail's drawing mode and screen mode buttons ([`show_draw_modes`]).
    pub(super) static MODE_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times this thread ran the Fill/Stroke proxy, the color chips and the mode buttons.
fn control_runs() -> (u64, u64, u64) {
    (crate::panels::PROXY_RUNS.with(std::cell::Cell::get), CHIP_RUNS.with(std::cell::Cell::get), MODE_RUNS.with(std::cell::Cell::get))
}

/// The height of a window whose Tools rail shows every control under the tools without scrolling.
const TALL: f32 = 2000.0;

/// A two-column Tools rail over a 200 by 200 point document in a [`TALL`] window, settled; returns the time of its
/// last frame.
fn settled_two_columns(app: &mut VectorcraftApp, ctx: &egui::Context) -> f64 {
    app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
    settled(app, ctx, 0.0, TALL);
    0.1
}

/// The Tools rail and Color panel show live shortcut hints, including after the rail has begun replaying.
#[test]
fn proxy_tips_follow_changed_and_removed_shortcuts() {
    let mut app = app_with(200, 200);
    app.run("window.panel", json!({"panel": "color"})).unwrap();
    let ctx = reader();
    app.run("window.toolbarColumns", json!({"double": true})).unwrap();
    settled(&mut app, &ctx, 0.0, 1400.0);
    let key = |id: &str| {
        craft::ui::runtime::commands::chord(&ctx, &crate::keymap::command_of(id)).expect("the command has a key").display(crate::keymap::platform())
    };
    let names = |nodes: Vec<Node>| nodes.into_iter().filter_map(|n| n.label().map(str::to_owned)).collect::<Vec<_>>();
    let initial_nodes = settled(&mut app, &ctx, 1.0, 1400.0);
    let initial = names(initial_nodes.clone());
    let focus = key("paint.toggleActive");
    for well in ["Fill", "Stroke"] {
        let label = format!("{well} ({focus}), double-click for the Color Picker");
        assert!(initial.iter().filter(|n| **n == label).count() >= 2, "both panels name {label:?}: {initial:?}");
    }
    let old = format!("Swap Fill and Stroke ({})", key("paint.swap"));
    let default = format!("Default Fill and Stroke ({})", key("paint.default"));
    for label in [&old, &default] {
        assert!(initial.iter().filter(|n| *n == label).count() >= 2, "both panels name {label:?}: {initial:?}");
    }
    let labels = [
        format!("Fill ({focus}), double-click for the Color Picker"),
        format!("Stroke ({focus}), double-click for the Color Picker"),
        old.clone(),
        default,
    ];
    let mut time = 4.0;
    for label in labels {
        for node in initial_nodes.iter().filter(|n| n.label() == Some(label.as_str())) {
            let rect = bounds(node).expect("the named control has bounds");
            let texts = review_8758_hovered_texts(&mut app, &ctx, time, rect.center());
            assert!(texts.contains(&label), "hovering the control paints {label:?}: {texts:?}");
            time += 3.0;
        }
    }
    let before = control_runs();
    app.run("shortcuts.set", json!({"id": "paint.swap", "shortcut": "Shift+F11", "force": true})).unwrap();
    let changed = names(settled(&mut app, &ctx, time, 1400.0));
    let new = format!("Swap Fill and Stroke ({})", key("paint.swap"));
    assert_ne!(new, old);
    assert!(changed.iter().filter(|n| **n == new).count() >= 2, "both panels name {new:?}: {changed:?}");
    assert!(!changed.contains(&old), "neither panel retains the old key");
    assert!(control_runs().0 > before.0, "the memoized rail redraws its changed hint");
    app.run("shortcuts.set", json!({"id": "paint.swap", "shortcut": ""})).unwrap();
    let removed = names(settled(&mut app, &ctx, time + 1.0, 1400.0));
    assert!(removed.iter().filter(|n| *n == "Swap Fill and Stroke").count() >= 2, "an unbound command keeps its label: {removed:?}");
    assert!(!removed.contains(&new), "neither panel retains the removed key");
}

/// Frames that change nothing the controls under the tools show replay them, the frames of a pointer move over the
/// canvas included, and the replayed controls still show and still take clicks.
#[test]
fn idle_and_canvas_hover_frames_replay_the_controls_under_the_tools() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let mut t = settled_two_columns(&mut app, &ctx);
    let before = control_runs();
    for i in 0..10 {
        t += 0.05;
        frame(&mut app, &ctx, t, vec![Event::PointerMoved(Pos2::new(700.0 + 7.0 * i as f32, 400.0))], TALL);
    }
    t += 0.05;
    let nodes = frame(&mut app, &ctx, t, vec![], TALL);
    assert_eq!(control_runs(), before, "idle and canvas hover frames run none of the controls");
    for label in ["Fill and Stroke", "Color (, or Shift+,)", "Draw Behind (Shift+D)", "Change Screen Mode (F)"] {
        assert!(shown(&named_rect(&nodes, label)), "{label} still shows");
    }
    click(&mut app, &ctx, t + 1.0, named_rect(&nodes, "Draw Behind (Shift+D)").center(), TALL);
    assert_eq!(app.session.draw_mode, vectorcraft_engine::DrawMode::Behind, "a replayed button takes a click");
}

/// With no document open the paint controls under the tools are dimmed: the Fill and Stroke proxy with its Swap and
/// Default buttons, the Color, Gradient and None chips and the drawing modes. Change Screen Mode stays on, and a new
/// document turns the others on.
#[test]
fn with_no_document_the_paint_controls_under_the_tools_are_dimmed() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
    let nodes = settled(&mut app, &ctx, 0.0, TALL);
    let names = crate::panels::proxy_names(&ctx);
    let paint = [
        names[0].as_str(),
        names[2].as_str(),
        names[3].as_str(),
        "Color (, or Shift+,)",
        "Gradient (. or Shift+.)",
        "None (/)",
        "Draw Normal (Shift+D)",
        "Draw Behind (Shift+D)",
    ];
    let disabled =
        |nodes: &[Node], label: &str| nodes.iter().find(|n| n.label() == Some(label)).unwrap_or_else(|| panic!("{label} is shown")).is_disabled();
    let on: Vec<&str> = paint.into_iter().filter(|label| !disabled(&nodes, label)).collect();
    assert!(on.is_empty(), "no document: {on:?} are not dimmed");
    assert!(!disabled(&nodes, "Change Screen Mode (F)"), "Change Screen Mode needs no document");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let nodes = settled(&mut app, &ctx, 1.0, TALL);
    for label in paint {
        assert!(!disabled(&nodes, label), "a document: {label} takes clicks");
    }
    // Home over the document leaves the paint controls on, since an edit made with one shows the document. The drawing
    // modes change no artwork, so they stay off under Home, as their menu commands are.
    app.run("app.home", json!({})).unwrap();
    let nodes = settled(&mut app, &ctx, 2.0, TALL);
    let modes = ["Draw Normal (Shift+D)", "Draw Behind (Shift+D)"];
    let off: Vec<&str> = paint.into_iter().filter(|label| !modes.contains(label) && disabled(&nodes, label)).collect();
    assert!(off.is_empty(), "Home over a document: {off:?} are dimmed");
    for label in modes {
        assert!(disabled(&nodes, label), "Home over a document: {label} is dimmed");
    }
}

/// The Width tool's options are in the Control bar: they select the tool and show a hidden bar and its Tool Options
/// group. With no document, whose bar has no options, nothing changes.
#[test]
fn the_width_tools_options_show_the_control_bar() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui.control_bar = false;
    app.ui.control_bar_hidden_groups = ["opacity", "toolOptions"].map(String::from).into();
    assert_eq!(app.run("tool.options", json!({ "tool": "width" })), Err("no document".to_string()));
    assert!(!app.ui.control_bar);
    app.run("file.new", json!({ "width": 200, "height": 200 })).unwrap();
    assert_eq!(app.run("tool.options", json!({ "tool": "width" })), Ok(json!({ "controlBar": true })));
    assert_eq!(app.session.tool_id(), "width");
    assert!(app.ui.control_bar, "the hidden bar shows");
    assert_eq!(app.ui.control_bar_hidden_groups, ["opacity".to_string()].into(), "the other hidden group stays hidden");

    app.select_tool("selection");
    app.ui.screen_mode = 3;
    let error = "the Control bar can't be shown in Presentation Mode";
    assert_eq!(app.run("tool.options", json!({ "tool": "width" })), Err(error.to_string()));
    assert_eq!(app.session.tool_id(), "selection");
}

/// The Width tool's options show the Control bar that Tab hid, also when the window has not drawn since that Tab.
#[test]
fn the_width_tools_options_show_the_bar_tab_hid() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    app.run("file.new", json!({ "width": 200, "height": 200 })).unwrap();
    app.run("window.dock", json!({})).unwrap();
    crate::testing::app_frame(&mut app, &ctx, Default::default());
    assert!(crate::panel_docking::tab_hidden(&app));
    app.run("tool.options", json!({ "tool": "width" })).unwrap();
    crate::testing::app_frame(&mut app, &ctx, Default::default());
    assert!(!crate::panel_docking::tab_hidden(&app));

    app.run("window.dock", json!({})).unwrap();
    app.run("tool.options", json!({ "tool": "width" })).unwrap();
    crate::testing::app_frame(&mut app, &ctx, Default::default());
    assert!(!crate::panel_docking::tab_hidden(&app), "the queued Tab does not hide the bar");

    app.run("window.panels", json!({})).unwrap();
    app.run("tool.options", json!({ "tool": "width" })).unwrap();
    crate::testing::app_frame(&mut app, &ctx, Default::default());
    assert!(!crate::panel_docking::panels_shown(&app), "a queued Shift+Tab still hides the panels, since it leaves the bar shown");
}

/// Show or Hide Panels from a menu, which the framework runs itself, hides the bars in the next frame; the Width tool's
/// options run before it leave the Control bar shown.
#[test]
fn the_width_tools_options_show_the_bar_a_menus_tab_would_hide() {
    use craft::ui::runtime::commands::{ChromeCommand, CommandSet as _, FireSource};
    for options in [false, true] {
        let mut app = app_with(200, 200);
        let ctx = reader();
        settled(&mut app, &ctx, 0.0, 900.0);
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 900.0)));
        let raw = egui::RawInput { time: Some(1.0), screen_rect, ..Default::default() };
        crate::testing::part_frame(&mut app, &ctx, raw, |app, ui| {
            commands::fire(ui.ctx(), CommandRef::new(ChromeCommand::TogglePanels.id()), FireSource::Menu);
            app.tick(ui.ctx());
            app.ui(ui);
        });
        assert!(!crate::panel_docking::tab_hidden(&app), "the bars hide in the next frame");
        if options {
            app.run("tool.options", json!({ "tool": "width" })).unwrap();
        }
        settled(&mut app, &ctx, 2.0, 900.0);
        assert_eq!(crate::panel_docking::tab_hidden(&app), !options);
    }
}

/// Full Screen Mode hides the Control bar: the Width tool's options show it with their switch, also while Shift+Tab shows
/// the panels, and running them again leaves it shown.
#[test]
fn the_width_tools_options_show_the_bar_in_full_screen() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let switch = |nodes: &[Node]| nodes.iter().any(|node| node.label() == Some("Start Arrow"));
    for panels in [false, true] {
        let mut app = app_with(200, 200);
        let ctx = reader();
        app.select_tool("width");
        app.run("view.screenMode", json!({ "mode": 2 })).unwrap();
        assert!(!switch(&settled(&mut app, &ctx, 0.0, 900.0)), "the mode hides the bar");
        if panels {
            app.run("window.panels", json!({})).unwrap();
            assert!(!switch(&settled(&mut app, &ctx, 1.0, 900.0)), "Shift+Tab shows the panels alone");
        }
        for (time, run) in [(2.0, "first"), (3.0, "second")] {
            app.run("tool.options", json!({ "tool": "width" })).unwrap();
            assert!(switch(&settled(&mut app, &ctx, time, 900.0)), "the {run} run, panels shown before: {panels}");
        }
        assert_eq!(app.ui.screen_mode, 2, "the mode stays");
    }
}

/// A double click on a tool button shows the error of options that can't open, such as the Artboard tool's with no
/// document; a tool without options shows nothing.
#[test]
fn a_double_click_shows_why_a_tools_options_do_not_open() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    assert!(app.run("tool.options", json!({ "tool": "pen" })).is_err(), "the Pen tool has no options");
    double_click_options(&mut app, "pen");
    assert_eq!(app.ui.status, "", "a tool without options shows nothing");
    double_click_options(&mut app, "artboard");
    assert_eq!(app.ui.status, "no document");
}

/// A new drawing mode, or a Show choice of the All Tools drawer, runs the mode buttons alone, and they show it.
#[test]
fn a_new_drawing_mode_runs_only_the_mode_buttons() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let mut t = settled_two_columns(&mut app, &ctx);
    let before = control_runs();
    app.run("view.drawMode", json!({ "mode": "behind" })).unwrap();
    t += 0.05;
    let nodes = frame(&mut app, &ctx, t, vec![], TALL);
    let after = control_runs();
    assert!(after.2 > before.2, "a new drawing mode runs the mode buttons");
    assert_eq!((after.0, after.1), (before.0, before.1), "the proxy and the chips replay");
    let pressed = |nodes: &[Node], label: &str| nodes.iter().find(|n| n.label() == Some(label)).and_then(Node::toggled);
    assert_eq!(pressed(&nodes, "Draw Behind (Shift+D)"), Some(Toggled::True));
    assert_eq!(pressed(&nodes, "Draw Normal (Shift+D)"), Some(Toggled::False));
    app.ui.toolbar_show.screen_mode = false;
    t += 0.05;
    let nodes = frame(&mut app, &ctx, t, vec![], TALL);
    assert!(control_runs().2 > after.2, "a Show choice runs the mode buttons");
    assert!(!nodes.iter().any(|n| n.label() == Some("Change Screen Mode (F)")), "a hidden button leaves");
}

/// A new last solid color runs the chips alone, and the Color chip paints it.
#[test]
fn a_new_last_color_runs_only_the_chips() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let t = settled_two_columns(&mut app, &ctx);
    let painted = |app: &mut VectorcraftApp, time: f64| {
        let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, TALL)));
        let mut out = crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), screen_rect, ..Default::default() });
        let nodes: Vec<Node> = out.platform_output.accesskit_update.take().map(|u| u.nodes.into_iter().map(|(_, n)| n).collect()).unwrap_or_default();
        let chip = named_rect(&nodes, "Color (, or Shift+,)");
        let shapes = crate::tests::labels::flat_painted_shapes(&out.shapes);
        let fills: Vec<egui::Color32> = shapes
            .iter()
            .filter(|s| chip.expand(0.01).contains_rect(s.visual_bounding_rect()))
            .filter_map(|s| match s {
                egui::Shape::Rect(r) => Some(r.fill),
                _ => None,
            })
            .collect();
        fills
    };
    let old = painted(&mut app, t + 0.05);
    let before = control_runs();
    app.session.last_solid = vectorcraft_color::Color::rgb(0.2, 0.6, 0.9);
    let new = painted(&mut app, t + 0.1);
    let after = control_runs();
    assert!(after.1 > before.1, "a new last color runs the chips");
    assert_eq!((after.0, after.2), (before.0, before.2), "the proxy and the mode buttons replay");
    assert_ne!(old, new, "the Color chip paints the new color");
}

/// A new fill or stroke, or a swap of the active proxy, runs the Fill/Stroke proxy alone.
#[test]
fn a_new_proxy_paint_runs_only_the_proxy() {
    let mut app = app_with(200, 200);
    let ctx = reader();
    let mut t = settled_two_columns(&mut app, &ctx);
    let before = control_runs();
    app.run("paint.swap", json!({})).unwrap();
    t += 0.05;
    frame(&mut app, &ctx, t, vec![], TALL);
    let after = control_runs();
    assert!(after.0 > before.0, "swapped paints run the proxy");
    assert_eq!((after.1, after.2), (before.1, before.2), "the chips and the mode buttons replay");
    app.run("paint.toggleActive", json!({})).unwrap();
    t += 0.05;
    frame(&mut app, &ctx, t, vec![], TALL);
    assert!(control_runs().0 > after.0, "a new active proxy runs the proxy");
}

/// Another RGB profile changes how the same paints display, so assigning one runs the chips and the proxy. The active
/// color settings are the whole process's, so the test runs in its own.
#[test]
fn a_new_color_profile_runs_the_chips_and_the_proxy() {
    if !crate::testing::in_own_process("toolbar::tests::a_new_color_profile_runs_the_chips_and_the_proxy") {
        return;
    }
    let mut app = app_with(200, 200);
    let ctx = reader();
    let mut t = settled_two_columns(&mut app, &ctx);
    let key = crate::panels::color_key();
    let before = control_runs();
    app.run("edit.assignProfile", json!({ "rgb": vectorcraft_color::cms::DISPLAY_P3 })).unwrap();
    t += 0.05;
    frame(&mut app, &ctx, t, vec![], TALL);
    assert_ne!(crate::panels::color_key(), key, "the new profile changes the color settings the previews use");
    let after = control_runs();
    assert!(after.0 > before.0, "the proxy runs");
    assert!(after.1 > before.1, "the chips run");
    assert_eq!(after.2, before.2, "the mode buttons replay");
}
