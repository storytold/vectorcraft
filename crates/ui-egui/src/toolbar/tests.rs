use egui::accesskit::{Node, Role, Toggled};
use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use craft::ui::dialog::DialogId;
use craft::ui::rails::ToolTips as _;

use super::*;

include!("../tests/support/toolbar/tests.rs");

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

/// One frame of the canvas alone over the view's rect: a fit or zoom a command asked for waits for the canvas (a view
/// request, canvas-w10 note 3).
fn canvas_pass(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("a window");
    let screen_rect = app.view().map(|v| v.rect);
    crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect, ..Default::default() }, crate::canvas::show);
}

use crate::testing::windowed;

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
    // Nothing selected: the transform and selection tools refuse, as their menu items are disabled. Rotate opens for the
    // preferences it holds.
    app.run("select.set", json!({"ids": []})).unwrap();
    assert_eq!(kind(&mut app, "rotate"), "rotate");
    for tool in ["scale", "reflect", "shear", "selection", "directSelection", "groupSelection", "sharedPoints"] {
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
        for (what, first, last) in [("the pair", "Fill and Stroke", "Fill and Stroke"), ("the chips", "Color", "None")] {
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
        let modes = named_rect(&two, "Draw Normal");
        let chips = named_rect(&two, "None");
        assert!(pair.bottom() <= chips.top() && chips.bottom() <= modes.top(), "{case}: the pair, the chips and the modes are apart");
        // The rail counts the grown pair in its height, so the last row of its footer shows whole.
        let (screen, edit) = (named_rect(&two, "Screen Mode"), named_rect(&two, "Edit Toolbar"));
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

/// A document with two rectangles joined by a selected connector from the first one's right port to a free point.
fn app_with_connector() -> (VectorcraftApp, u64, u64) {
    let mut app = app_with(600, 400);
    let left = app.run("shape.rectangle", json!({"x": 60, "y": 100, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    app.run("shape.rectangle", json!({"x": 400, "y": 250, "width": 60, "height": 60})).unwrap();
    let wire = app
        .run("connector.create", json!({"start": {"object": left, "port": "right"}, "end": [300, 300], "route": "straight", "arrow": false}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    (app, left, wire)
}

/// The connector switches show what the selected connectors' strokes have, and a mixed state where they differ.
#[test]
fn the_connector_switches_are_mixed_when_the_selected_connectors_differ() {
    let (mut app, _, wire) = app_with_connector();
    let other = app.run("connector.create", json!({"start": [100, 300], "end": [300, 350]})).unwrap()["id"].as_u64().unwrap();
    app.run("stroke.set", json!({"dash": [6, 4]})).unwrap();
    let dashed = |app: &VectorcraftApp, ids: &[u64]| {
        let ids: Vec<_> = ids.iter().map(|id| vectorcraft_doc::NodeId(*id)).collect();
        super::connectors_share(app.session.active().unwrap(), app.session.shown_stroke().as_ref(), &ids, app.session.appearance_item(), |stroke| {
            stroke.dash.is_some()
        })
    };
    app.run("select.set", json!({"ids": [wire, other]})).unwrap();
    assert_eq!(dashed(&app, &[wire, other]), Mixed::Mixed);
    app.run("select.set", json!({"ids": [other]})).unwrap();
    assert_eq!(dashed(&app, &[other]), Mixed::Same(true));
    app.run("select.set", json!({"ids": [wire]})).unwrap();
    assert_eq!(dashed(&app, &[wire]), Mixed::Same(false));
}

/// With only connectors selected the Contextual Task Bar has the connector's controls and its stroke's colour, and
/// none of a path's actions; with a shape selected too it is the bar of any objects.
#[test]
fn the_task_bar_of_a_selected_connector_has_its_controls_in_place_of_a_paths_actions() {
    use crate::canvas::task_bar::Chip;
    use crate::tests::panel_harness::Panel;
    use crate::tests::taskbar::offer;

    let (mut app, left, wire) = app_with_connector();
    let labels = |app: &mut VectorcraftApp| offer(app).unwrap().actions.iter().map(|action| action.0).collect::<Vec<_>>();
    let own = labels(&mut app);
    assert!(own.contains(&"Smart Connector") && !own.contains(&"Edit Path") && !own.contains(&"Simplify"), "{own:?}");
    let chips = offer(&mut app).unwrap().chips;
    assert_eq!(chips, [Chip::Stroke], "the line's colour, and neither a fill nor Lock");
    app.run("select.set", json!({"ids": [left, wire]})).unwrap();
    assert!(!labels(&mut app).contains(&"Smart Connector"));
    app.run("select.set", json!({"ids": [wire]})).unwrap();
    // The Smart Connector tool has the same bar for the connector it leaves selected, and none for other art.
    app.run("tool.select", json!({"tool": vectorcraft_tools::connector::ID})).unwrap();
    assert_eq!(labels(&mut app), own);
    app.run("select.set", json!({"ids": [left]})).unwrap();
    assert!(offer(&mut app).is_none(), "the tool has no bar for a shape");
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    app.run("select.set", json!({"ids": [wire]})).unwrap();

    let mut panel = Panel::new(app, connector_bar);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": wire})).unwrap();
    panel.click("Rounded Elbow");
    panel.frame();
    assert_eq!(info(&panel)["route"], "rounded");
    assert!(panel.read_out().iter().any(|line| line.contains("Corner Radius")), "a rounded elbow has its radius: {:?}", panel.read_out());
    let dashed = |panel: &Panel| {
        let app = panel.app();
        let st = app.session.active().unwrap();
        st.doc.node(vectorcraft_doc::NodeId(wire)).unwrap().appearance.painted_strokes().next().unwrap().dash.is_some()
    };
    assert!(!dashed(&panel));
    panel.click("Dashed");
    panel.frame();
    assert!(dashed(&panel));
}

#[test]
fn the_connector_section_sets_the_route_the_ports_and_the_stroke_of_the_selected_connector() {
    use craft::ui::contract::Role as Kind;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let (app, left, wire) = app_with_connector();
    assert!(connector_selected(&app));
    let mut panel = Panel::new(app, connector_section);
    let info = |panel: &Panel| panel.app().run("connector.get", json!({"id": wire})).unwrap();
    let end_arrow = |panel: &Panel| {
        let app = panel.app();
        let st = app.session.active().unwrap();
        let node = st.doc.node(vectorcraft_doc::NodeId(wire)).unwrap();
        let stroke = node.appearance.painted_strokes().next().unwrap();
        (stroke.end_arrow.is_some(), stroke.dash.is_some())
    };
    assert_eq!(info(&panel)["route"], "straight");
    assert!(panel.read_out().iter().any(|line| line.contains("Not attached")), "the free end says so: {:?}", panel.read_out());

    // The routes are a row of icons, each named by its route.
    panel.click("Curved");
    panel.frame();
    assert_eq!(info(&panel)["route"], "curved", "the route whose icon is clicked is chosen");

    panel.click_role("Start:", Kind::COMBO_BOX);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(info(&panel)["start"], json!({"object": left, "port": "auto"}), "two entries above Right is Automatic Side");

    assert_eq!(end_arrow(&panel), (false, false));
    panel.click("End Arrowhead");
    panel.click("Dashed");
    panel.frame();
    assert_eq!(end_arrow(&panel), (true, true), "the switches set the connector's stroke");

    // Other art in the selection hides the stroke switches, which would restyle it too.
    panel.app().run("select.all", json!({})).unwrap();
    panel.frame();
    let shown = panel.read_out();
    assert!(shown.iter().any(|line| line.contains("Route:")) && !shown.iter().any(|line| line.contains("Dashed")), "{shown:?}");
}

#[test]
fn the_connector_tool_shows_its_options_in_the_control_bar() {
    use crate::tests::panel_harness::Panel;

    let mut app = app_with(300, 300);
    app.run("tool.select", json!({"tool": vectorcraft_tools::connector::ID})).unwrap();
    let mut panel = Panel::new(app, control_bar_options);
    assert_eq!(panel.app().session.tool_options()["float"], true);
    panel.click("Attach to Whole Shapes");
    panel.frame();
    assert_eq!(panel.app().session.tool_options()["float"], false);
    let shown = panel.read_out();
    assert!(shown.iter().any(|line| line.contains("Route")) && shown.iter().any(|line| line.contains("Arrowhead")), "{shown:?}");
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
        shown.extend(crate::testing::labels::text_shapes(&out).into_iter().map(|(text, _)| text.galley.text().to_string()));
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
    let chords = crate::menus::all_shortcuts_of(&app, "help.commandPalette");
    assert!(!chords.is_empty(), "the native Search command has its current shortcut");
    let expected = crate::keymap::with_keys("Search commands, tools, panels and effects", &chords);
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

/// #16862: a hover text lists every shortcut of its command, in the toolbar's Search button, its paint chips, its drawing
/// and screen modes and a tool's tip, and follows a set chosen while the toolbar shows. A menu row keeps the first.
#[test]
fn hover_texts_list_every_shortcut_of_a_command() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let platform = crate::keymap::platform();
    let written = |text: &str| craft::keymap::Chord::parse(text).unwrap().display(platform);
    let listed = |texts: &[&str]| texts.iter().map(|text| written(text)).collect::<Vec<_>>().join(", ");
    let mut app = app_with(300, 300);
    app.run("window.toolbarColumns", json!({"double": true})).unwrap();
    let ctx = reader();
    settled(&mut app, &ctx, 0.0, 1400.0);
    let at = |app: &mut VectorcraftApp, t: f64, label: &str| {
        let nodes = settled(app, &ctx, t, 1400.0);
        if label == "Search commands" { bounds(review_8758_button(app, &ctx, &nodes, label)).unwrap() } else { named_rect(&nodes, label) }.center()
    };
    let mut t = 10.0;
    let mut hover = |app: &mut VectorcraftApp, label: &str, expected: &str| {
        let pos = at(app, t, label);
        let texts = review_8758_hovered_texts(app, &ctx, t + 1.0, pos);
        assert!(texts.iter().any(|text| text == expected), "{expected} in {texts:?}");
        t += 10.0;
    };
    hover(&mut app, "Color", &format!("Color ({} · {})", written(","), written("Shift+,")));
    hover(&mut app, "Gradient", &format!("Gradient ({})", listed(&[".", "Shift+."])));
    hover(&mut app, "None", &format!("None ({})", written("/")));
    hover(&mut app, "Draw Behind", &format!("Draw Behind ({})", written("Shift+D")));
    hover(&mut app, "Screen Mode", &format!("Screen Mode ({})", written("F")));

    let many = ["F5", "F6", "F7", "F8", "F9"];
    let pen_keys = ["Shift+F10", "Shift+F11"];
    let color = ["Cmd+Alt+Shift+F1", "Cmd+Alt+Shift+F2"];
    let draw = ["Cmd+Alt+Shift+F3", "Cmd+Alt+Shift+F4"];
    let mut overrides = craft::keymap::Overrides::new();
    let sets = [
        ("help.commandPalette", &many[..]),
        ("tool:pen", &pen_keys[..]),
        ("paint.lastColor", &color[..]),
        ("paint.none", &[]),
        ("view.drawMode", &draw[..]),
    ];
    for (id, texts) in sets {
        assert!(overrides.insert(crate::keymap::stored_key(id), texts.iter().map(ToString::to_string).collect()));
    }
    app.ui.shortcut_sets.save_as("Mine", overrides, &crate::shortcut_editor::BUILTINS).unwrap();
    crate::shortcut_editor::use_active_set(&mut app);
    let search_keys =
        |app: &VectorcraftApp| craft::keymap::Chord::display_list(&crate::menus::all_shortcuts_of(app, "help.commandPalette"), platform);
    assert_eq!(search_keys(&app), listed(&many), "before the window draws with the new set");
    hover(&mut app, "Search commands", &format!("Search commands, tools, panels and effects ({})", listed(&many)));
    assert_eq!(search_keys(&app), listed(&many), "after the window drew with it");
    hover(&mut app, "Color", &format!("Color ({})", listed(&color)));
    hover(&mut app, "None", "None");
    hover(&mut app, "Draw Behind", &format!("Draw Behind ({})", listed(&draw)));

    let pen = vectorcraft_tools::catalog::tool_info("pen").expect("the Pen tool");
    assert_eq!(tip(&ctx, pen), format!("Pen Tool ({})", listed(&pen_keys)));
    assert_eq!(crate::menus::shortcut_of(&app, "tool:pen").map(|chord| chord.display(platform)), Some(written(pen_keys[0])), "a menu row");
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
    let screen_mode = named_rect(&nodes, "Screen Mode");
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
    for label in ["Fill and Stroke", "Color", "Draw Behind", "Screen Mode"] {
        assert!(shown(&named_rect(&nodes, label)), "{label} still shows");
    }
    click(&mut app, &ctx, t + 1.0, named_rect(&nodes, "Draw Behind").center(), TALL);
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
    let paint = [names[0].as_str(), names[2].as_str(), names[3].as_str(), "Color", "Gradient", "None", "Draw Normal", "Draw Behind"];
    let disabled = |nodes: &[Node], label: &str| named(nodes, label).unwrap_or_else(|| panic!("{label} is shown")).is_disabled();
    let on: Vec<&str> = paint.into_iter().filter(|label| !disabled(&nodes, label)).collect();
    assert!(on.is_empty(), "no document: {on:?} are not dimmed");
    assert!(!disabled(&nodes, "Screen Mode"), "Change Screen Mode needs no document");
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let nodes = settled(&mut app, &ctx, 1.0, TALL);
    for label in paint {
        assert!(!disabled(&nodes, label), "a document: {label} takes clicks");
    }
    // Home over the document leaves the paint controls on, since an edit made with one shows the document. The drawing
    // modes change no artwork, so they stay off under Home, as their menu commands are.
    app.run("app.home", json!({})).unwrap();
    let nodes = settled(&mut app, &ctx, 2.0, TALL);
    let modes = ["Draw Normal", "Draw Behind"];
    let off: Vec<&str> = paint.into_iter().filter(|label| !modes.contains(label) && disabled(&nodes, label)).collect();
    assert!(off.is_empty(), "Home over a document: {off:?} are dimmed");
    for label in modes {
        assert!(disabled(&nodes, label), "Home over a document: {label} is dimmed");
    }
}

/// #16764: the dimmed Draw Inside button's tooltip says what to select. Home over the document dims the button with a
/// path selected too.
#[test]
fn the_dimmed_draw_inside_button_says_what_to_select() {
    const INSIDE: &str = "Draw Inside";
    let mut app = app_with(200, 200);
    let ctx = reader();
    app.run("window.toolbarColumns", json!({ "double": true })).unwrap();
    let reason = vectorcraft_engine::DRAW_INSIDE_NEEDS_TARGET;
    let told = |app: &mut VectorcraftApp, t: f64| {
        let nodes = settled(app, &ctx, t, 1400.0);
        let rect = named_rect(&nodes, INSIDE);
        assert!(shown(&rect), "the button is in view: {rect:?}");
        let texts = review_8758_hovered_texts(app, &ctx, t + 1.0, rect.center());
        let tip = crate::keymap::with_keys("Draw Inside", &crate::menus::all_shortcuts_of(app, "view.drawMode"));
        assert!(texts.iter().any(|text| text.contains(&tip)), "the tooltip names the button and its key, {tip}: {texts:?}");
        texts.iter().any(|text| text.contains(reason))
    };
    assert!(told(&mut app, 0.0), "nothing selected: the tooltip gives the reason");
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    assert!(!told(&mut app, 10.0), "one path selected: the tooltip gives no reason");
    app.run("app.home", json!({})).unwrap();
    let nodes = settled(&mut app, &ctx, 20.0, TALL);
    let inside = nodes.iter().find(|n| n.label() == Some(INSIDE)).expect("the button is shown under Home");
    assert!(inside.is_disabled(), "Home over the document");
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

/// The settings a right click offers. Scale, Hand and Direct Selection have a double-click and no settings, and Pen has
/// neither.
#[test]
fn tool_settings_open_for_the_tools_that_have_them() {
    let mut app = windowed(app_with(300, 200));
    let open = |app: &mut VectorcraftApp, params: Value| app.run("tool.settings", params);
    for (tool, dialog) in [("selection", "selectionToolSettings"), ("rotate", "rotate"), ("eyedropper", "eyedropperOptions")] {
        assert_eq!(open(&mut app, json!({ "tool": tool })).unwrap()["dialog"], dialog, "{tool}");
    }
    for tool in ["scale", "hand", "directSelection", "pen"] {
        assert_eq!(open(&mut app, json!({ "tool": tool })), Err(format!("the {tool} tool has no settings")));
        assert!(menu_tool(tool).settings.is_none(), "{tool}");
    }
    assert_eq!(open(&mut app, json!({ "tool": "none" })), Err("unknown tool `none`".into()));
    for bad in [json!(3), json!(null)] {
        assert_eq!(open(&mut app, json!({ "tool": bad })), Err("`tool` must be a string".into()), "{bad}");
    }
    assert_eq!(open(&mut app, json!({ "tol": "rotate" })), Err("unknown parameter `tol`; the command takes: tool".into()));
    assert_eq!(open(&mut app, json!([])), Err("the params must be an object, not []".into()));
    // Without a tool, the active one's.
    app.select_tool("selection");
    assert_eq!(open(&mut app, json!({})).unwrap()["dialog"], "selectionToolSettings");
    app.select_tool("pen");
    assert_eq!(open(&mut app, json!({})), Err("the pen tool has no settings".into()));

    // Without a window no dialog opens. The rectangle is selected, so Rotate has something to turn.
    let mut app = app_with(300, 200);
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 20})).unwrap();
    for tool in ["selection", "rotate", "eyedropper"] {
        assert_eq!(open(&mut app, json!({ "tool": tool })), Err("no window".into()), "{tool}");
    }
}

/// A right click on a group's button lists its tools and the settings of the tool it shows, which need not be the first
/// tool of the group, and the row opens the settings of that tool.
#[test]
fn a_right_click_on_a_group_opens_the_settings_of_the_tool_it_shows() {
    let mut app = windowed(app_with(300, 200));
    app.run("window.toolbarAdvanced", json!({"advanced": true})).unwrap();
    let ctx = app.ui_ctx.clone().expect("a window");
    // The rail remembers the group's tool in a frame that shows it active.
    app.select_tool("blobBrush");
    settled(&mut app, &ctx, 0.0, 2000.0);
    app.select_tool("selection");
    let at = tool_rect(&settled(&mut app, &ctx, 0.5, 2000.0), "blobBrush").center();
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, 1.0, vec![Event::PointerMoved(at), button(true)], 2000.0);
    frame(&mut app, &ctx, 1.05, vec![button(false)], 2000.0);
    let nodes = settled(&mut app, &ctx, 1.1, 2000.0);
    let row = named_rect(&nodes, "Blob Brush Tool Settings…").center();
    click(&mut app, &ctx, 2.0, row, 2000.0);
    settled(&mut app, &ctx, 2.2, 2000.0);
    let (_, opened) = tool_dialog(&app).expect("the settings are open");
    let mut options = |tool: &str, time| {
        app.run("tool.options", json!({ "tool": tool })).unwrap();
        settled(&mut app, &ctx, time, 2000.0);
        tool_dialog(&app).expect("the options are open").1
    };
    assert_eq!(opened, options("blobBrush", 3.0));
    assert_ne!(opened, options("paintbrush", 4.0), "the group's first tool has other options");
}

/// A right click on the Selection tool, which is alone in its slot, offers its settings alone, and the row opens them.
#[test]
fn a_right_click_on_the_selection_tool_opens_its_settings() {
    let mut app = windowed(app_with(300, 200));
    let ctx = app.ui_ctx.clone().expect("a window");
    ctx.enable_accesskit();
    let menu_rows = |nodes: &[Node]| -> Vec<String> {
        nodes.iter().filter(|n| matches!(n.role(), Role::MenuItem | Role::MenuItemCheckBox)).filter_map(|n| n.label().map(str::to_owned)).collect()
    };
    let nodes = settled(&mut app, &ctx, 0.0, 1000.0);
    let at = tool_rect(&nodes, "selection").center();
    // The window's menu bar has menu items too.
    let menu_bar = menu_rows(&nodes);
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, 1.0, vec![Event::PointerMoved(at), button(true)], 1000.0);
    frame(&mut app, &ctx, 1.05, vec![button(false)], 1000.0);
    let nodes = settled(&mut app, &ctx, 1.1, 1000.0);
    let mut rows = menu_rows(&nodes);
    rows.retain(|row| !menu_bar.contains(row));
    assert_eq!(rows, ["Selection Tool Settings…"]);
    let row = named_rect(&nodes, "Selection Tool Settings…").center();
    click(&mut app, &ctx, 2.0, row, 1000.0);
    settled(&mut app, &ctx, 2.2, 1000.0);
    let (_, fields) = tool_dialog(&app).expect("the settings are open");
    assert_eq!(fields["marqueeSelection"], json!("touching"));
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
    assert_eq!(pressed(&nodes, "Draw Behind"), Some(Toggled::True));
    assert_eq!(pressed(&nodes, "Draw Normal"), Some(Toggled::False));
    app.ui.toolbar_show.screen_mode = false;
    t += 0.05;
    let nodes = frame(&mut app, &ctx, t, vec![], TALL);
    assert!(control_runs().2 > after.2, "a Show choice runs the mode buttons");
    assert!(!nodes.iter().any(|n| n.label() == Some("Screen Mode")), "a hidden button leaves");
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
        let chip = named_rect(&nodes, "Color");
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

/// The straight lines in the Tools rail, the Control bar, the Document Bar and the status bar of the whole window, by
/// bar and each with its box and color, after enough frames for a changed bar to be drawn again. The lines of a bar
/// whose drawing is kept count too.
fn bar_lines(app: &mut VectorcraftApp, ctx: &egui::Context) -> Vec<(&'static str, Vec<(egui::Rect, egui::Color32)>)> {
    settled(app, ctx, 0.0, TALL);
    let screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, TALL)));
    let mut out = crate::testing::app_frame(app, ctx, egui::RawInput { time: Some(0.2), screen_rect, ..Default::default() });
    let update = out.platform_output.accesskit_update.take().expect("the frame reports its controls");
    let nodes: Vec<Node> = update.nodes.into_iter().map(|(_, node)| node).collect();
    let areas = [
        ("Tools", review_8758_panel(app, ctx)),
        ("Control", named_rect(&nodes, "Control")),
        ("Document Bar", named_rect(&nodes, "Document Bar")),
        ("Status Bar", named_rect(&nodes, "Status Bar")),
    ];
    let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
    let lines_in = |area: egui::Rect| {
        let line = |shape: &egui::Shape| match shape {
            egui::Shape::LineSegment { points, stroke } => Some((egui::Rect::from_two_pos(points[0], points[1]), stroke.color)),
            _ => None,
        };
        shapes.iter().filter_map(line).filter(|(line, _)| area.contains_rect(*line)).collect::<Vec<_>>()
    };
    areas.into_iter().map(|(bar, area)| (bar, lines_in(area))).collect()
}

/// Panel Dividers sets the look of the lines between the groups of the toolbar, the Control bar, the Document Bar and
/// the status bar at once, in the places they have. Accent Glow is the plain line of Accent Tint there, and with high
/// contrast every choice has the same line.
#[test]
fn panel_dividers_change_the_lines_of_every_bar() {
    let mut app = app_with(200, 200);
    app.ui.control_bar = true;
    app.ui.document_bar = Some(true);
    let ctx = reader();
    let versions = |app: &VectorcraftApp| {
        [
            ("Tools", rail_version(app, &ctx, &Owner::Tools)),
            ("Control", crate::chrome::control_version(app, &ctx)),
            ("Document Bar", crate::chrome::document_bar_version(app, &ctx)),
            ("Status Bar", crate::chrome::status_version(app, &ctx)),
        ]
    };
    let choose = |app: &mut VectorcraftApp, choice: &str| {
        app.run("prefs.set", json!({"key": "panelDividers", "value": choice})).unwrap();
        bar_lines(app, &ctx)
    };
    let gray = choose(&mut app, "gray");
    let before = versions(&app);
    let tint = choose(&mut app, "tint");
    for ((bar, old), (_, new)) in before.into_iter().zip(versions(&app)) {
        assert!(old.is_some(), "{bar} is kept while nothing it shows changes");
        assert_ne!(old, new, "{bar} is drawn again with another choice");
    }
    for ((bar, gray), (_, tint)) in gray.iter().zip(&tint) {
        assert_ne!(gray, tint, "{bar}: Accent Tint has a color of its own");
        let places = |lines: &[(egui::Rect, egui::Color32)]| lines.iter().map(|(line, _)| *line).collect::<Vec<_>>();
        assert_eq!(places(gray), places(tint), "{bar}: the lines keep their places");
    }
    assert_eq!(choose(&mut app, "glow"), tint, "Accent Glow has the lines of Accent Tint");
    assert_eq!(choose(&mut app, "gray"), gray, "Gray again");
    app.run("prefs.set", json!({"key": "uiContrast", "value": "high"})).unwrap();
    let high = choose(&mut app, "gray");
    for (bar, lines) in &high {
        assert!(!lines.is_empty(), "{bar} has separators with high contrast");
    }
    for choice in ["tint", "glow"] {
        assert_eq!(choose(&mut app, choice), high, "{choice}: high contrast has one line for every choice");
    }
}
