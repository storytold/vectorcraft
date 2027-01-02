use egui::{Event, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
use vectorcraft_engine::Session;

use super::*;

include!("../../../ui-egui/src/tests/support/edit_toolbar/tests.rs");

/// The rail's Edit Toolbar button while the drawer is open: the node of that name outside the drawer, whose title has
/// the name too. Its size does not tell it apart: scrolled out of view, the button keeps a node with no width or height.
fn rail_button(nodes: &Nodes) -> Rect {
    let open = drawer(nodes);
    named(nodes, EDIT).into_iter().find(|r| !open.contains(r.center())).expect("the rail's Edit Toolbar button")
}

/// The Show section's controls (#1736): each shows (true), hides (false) or toggles, saved with
/// the preferences; an unknown control is an error naming them.
#[test]
fn toolbar_show_turns_the_controls_under_the_tools_on_and_off() {
    let mut app = app();
    let all_on = json!({"fillStroke": true, "coloring": true, "drawMode": true, "screenMode": true});
    assert_eq!(app.run("toolbar.show", json!({})).unwrap(), all_on);
    assert_eq!(app.run("toolbar.show", json!({"control": "coloring"})).unwrap()["coloring"], json!(false));
    assert_eq!(app.run("toolbar.show", json!({"control": "screenMode", "on": false})).unwrap()["screenMode"], json!(false));
    assert!(!app.ui.toolbar_show.coloring && !app.ui.toolbar_show.screen_mode && app.ui.toolbar_show.fill_stroke);
    let err = app.run("toolbar.show", json!({"control": "swatches"})).unwrap_err();
    assert!(err.contains("swatches") && err.contains("fillStroke"), "{err}");
    // Saved with the preferences; older preferences show them all.
    let saved = serde_json::to_value(&app.ui).unwrap();
    assert_eq!(serde_json::from_value::<crate::state::UiState>(saved).unwrap().toolbar_show, app.ui.toolbar_show);
    let mut old = serde_json::to_value(&app.ui).unwrap();
    old.as_object_mut().unwrap().remove("toolbar_show");
    assert_eq!(serde_json::from_value::<crate::state::UiState>(old).unwrap().toolbar_show, crate::state::ToolbarShow::default());
}

/// The drawer's Show toggles are labeled: they sit in a field named "Show" whose label comes before them.
#[test]
fn the_drawer_labels_its_show_toggles() {
    let mut app = app();
    let ctx = ctx();
    settle(&mut app, &ctx, 0.0);
    app.run("window.editToolbar", json!({"open": true})).unwrap();
    let nodes = settle(&mut app, &ctx, 1.0);
    let open = drawer(&nodes);
    let first = inside(&nodes, "Fill and Stroke Controls", open);
    let label = named(&nodes, "Show").into_iter().chain(named(&nodes, "Show:")).find(|r| open.contains(r.center())).unwrap_or_else(|| {
        panic!("the drawer shows a Show label: {:?}", nodes.iter().filter(|(_, r)| open.contains(r.center())).collect::<Vec<_>>())
    });
    assert!(label.expand(0.5).contains_rect(first), "the Show field {label:?} holds the toggles {first:?}");
    assert!(label.left() < first.left(), "the Show label in {label:?} comes before the toggles {first:?}");
}

/// One whole app frame at `time` in a window of `size`; returns the named nodes it drew.
fn frame_in(app: &mut VectorcraftApp, ctx: &egui::Context, size: egui::Vec2, time: f64, events: Vec<Event>) -> Nodes {
    let input = RawInput { time: Some(time), events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, input);
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes
        .into_iter()
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((n.label()?.to_string(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
        })
        .collect()
}

/// The drawer, opened with `window.editToolbar` in a window of `size`, after it settles; returns the last frame's
/// nodes and the time of the next frame.
fn open_drawer(app: &mut VectorcraftApp, ctx: &egui::Context, size: egui::Vec2) -> (Nodes, f64) {
    frame_in(app, ctx, size, 0.0, vec![]);
    app.run("window.editToolbar", json!({"open": true})).unwrap();
    let mut time = 1.0;
    let mut nodes = Vec::new();
    for _ in 0..3 {
        nodes = frame_in(app, ctx, size, time, vec![]);
        time += 0.05;
    }
    assert!(app.ui.tools_drawer, "premise: the drawer is open");
    (nodes, time)
}

/// Clicking the drawer's Draw Mode Controls toggle again and again leaves the drawer open, in one and two columns
/// and in a window short enough that the Tools panel scrolls. The toggle adds or removes a whole row under the
/// tools, above the Edit Toolbar button the drawer opened from.
#[test]
fn toggling_draw_mode_controls_keeps_the_drawer_open() {
    let label = "Draw Mode Controls";
    for double in [false, true] {
        for size in [SCREEN, vec2(1000.0, 420.0)] {
            let mut app = app();
            let ctx = ctx();
            app.run("window.toolbarColumns", json!({ "double": double })).unwrap();
            let (mut nodes, mut time) = open_drawer(&mut app, &ctx, size);
            for n in 0..4 {
                let at = inside(&nodes, label, drawer(&nodes)).center();
                let before = rail_button(&nodes);
                frame_in(&mut app, &ctx, size, time, vec![Event::PointerMoved(at), button(at, true)]);
                frame_in(&mut app, &ctx, size, time + 0.05, vec![button(at, false)]);
                for k in 2..5 {
                    nodes = frame_in(&mut app, &ctx, size, time + 0.05 * f64::from(k), vec![]);
                }
                time += 0.5;
                assert_eq!(app.ui.toolbar_show.draw_mode, n % 2 == 1, "click {} on {label} should toggle the row", n + 1);
                assert!(app.ui.tools_drawer, "click {} on {label} closed the drawer (two columns {double}, window {size:?})", n + 1);
                // The tall window shows the whole rail; the short one clips the button's bounds to the rail's view.
                if size == SCREEN {
                    let after = rail_button(&nodes);
                    assert!(
                        (after.center().y - before.center().y).abs() > 1.0,
                        "click {} on {label} should move the Edit Toolbar button: {before:?} to {after:?} (two columns {double})",
                        n + 1
                    );
                }
            }
            assert!(app.ui.toolbar_show.draw_mode, "four clicks on {label} leave it on (two columns {double}, window {size:?})");
        }
    }
}

/// Scrolling the Tools panel a few points at a time, from its foot up, leaves the drawer open while the Edit Toolbar
/// button passes out of the rail's view.
#[test]
fn scrolling_the_tools_panel_keeps_the_drawer_open() {
    let size = vec2(1000.0, 420.0);
    let wheel = |dy: f32| Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, dy),
        modifiers: Default::default(),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let mut app = app();
    let ctx = ctx();
    let (nodes, mut time) = open_drawer(&mut app, &ctx, size);
    let at = pos2(rail_button(&nodes).center().x, size.y / 2.0);
    frame_in(&mut app, &ctx, size, time, vec![Event::PointerMoved(at), wheel(-5000.0)]);
    for _ in 0..4 {
        time += 0.05;
        frame_in(&mut app, &ctx, size, time, vec![Event::PointerMoved(at)]);
    }
    assert!(app.ui.tools_drawer, "premise: scrolled to the foot, the drawer is open");
    let mut nodes = frame_in(&mut app, &ctx, size, time + 0.01, vec![]);
    let foot = rail_button(&nodes);
    assert!(foot.is_positive(), "premise: scrolled to the foot, the rail shows its Edit Toolbar button: {foot:?}");
    for step in 0..30 {
        time += 0.05;
        frame_in(&mut app, &ctx, size, time, vec![Event::PointerMoved(at), wheel(2.0)]);
        for _ in 0..3 {
            time += 0.05;
            nodes = frame_in(&mut app, &ctx, size, time, vec![Event::PointerMoved(at)]);
        }
        assert!(app.ui.tools_drawer, "a scroll up by {} points closed the drawer", 2 * (step + 1));
    }
    let gone = rail_button(&nodes);
    assert!(!gone.is_positive(), "the scroll took the rail's Edit Toolbar button out of view: {foot:?}, then {gone:?}");
}

/// A toolbar edited and saved before the Enclosing Lasso Tool joined the Lasso group keeps its
/// saved layout: the tool stays in the drawer until Reset Toolbar or a drag adds it.
#[test]
fn a_saved_toolbar_without_enclosing_lasso_keeps_its_layout() {
    let mut app = app();
    let id = vectorcraft_tools::addons::enclosing_lasso::ID;
    let saved = ToolbarCategory { name: Some("Select".into()), slots: vec![["lasso", "magicWand"].iter().map(|t| t.to_string()).collect()] };
    app.ui.toolbar_edits = ToolbarEdits { basic: Some(vec![saved]), ..Default::default() };
    *app.ui = std::mem::take(&mut app.ui).sanitized();
    assert_eq!(slots(&app), [["lasso", "magicWand"]]);
    assert!(slot_of(&app, id).is_none());
    app.run("toolbar.reset", json!({})).unwrap();
    let slot = slot_of(&app, "lasso").map(|i| slots(&app)[i].clone());
    assert!(slot.is_some_and(|s| s.contains(&id)), "Reset Toolbar adds it");
}

#[test]
fn the_commands_add_move_remove_and_reset_tools() {
    let mut app = app();
    let shipped = slots(&app);
    // At the end; the toolbar's slots come back.
    let r = app.run("toolbar.addTool", json!({"tool": "artboard"})).unwrap();
    assert_eq!(r, json!(slots(&app)));
    assert_eq!(slots(&app).last().unwrap(), &["artboard"]);
    // Before the first slot, moved out of its group.
    app.run("toolbar.addTool", json!({"tool": "magicWand", "slot": 0})).unwrap();
    assert_eq!(&slots(&app)[..3], [&["magicWand"][..], &["selection"], &["directSelection", "groupSelection", "sharedPoints", "selectByPath"]]);
    assert_eq!(slots(&app)[3], ["lasso", "enclosingLasso", "polygonalLasso"]);
    // After a slot, and into a group (last), moved out of the Rectangle group.
    app.run("toolbar.addTool", json!({"tool": "slice", "slot": 1, "place": "after"})).unwrap();
    assert_eq!(slots(&app)[2], ["slice"]);
    let ellipse = slot_of(&app, "ellipse").unwrap();
    app.run("toolbar.addTool", json!({"tool": "star", "slot": ellipse, "place": "group"})).unwrap();
    assert_eq!(slots(&app)[ellipse], ["ellipse", "star"]);
    assert!(!slots(&app)[slot_of(&app, "rectangle").unwrap()].contains(&"star"));
    // Onto its own group: nothing changes.
    let before = slots(&app);
    app.run("toolbar.addTool", json!({"tool": "ellipse", "slot": ellipse, "place": "group"})).unwrap();
    assert_eq!(slots(&app), before);
    // The category label still names the first slot of its category.
    assert_eq!(crate::toolbar::slots(&app)[0].0, Some("Select"));
    // Out: one tool, or its whole group; an emptied slot goes.
    app.run("toolbar.removeTool", json!({"tool": "ellipse"})).unwrap();
    assert_eq!(slots(&app)[ellipse], ["star"]);
    app.run("toolbar.removeTool", json!({"tool": "addAnchor", "group": true})).unwrap();
    assert!(slot_of(&app, "pen").is_none() && slot_of(&app, "addAnchor").is_none());
    // Bad params change nothing.
    let before = slots(&app);
    for p in [
        json!({}),
        json!({"tool": "nope"}),
        json!({"tool": "pen", "slot": 999}),
        json!({"tool": "pen", "slot": -1}),
        json!({"tool": "pen", "place": "inside"}),
    ] {
        assert!(app.run("toolbar.addTool", p.clone()).is_err(), "{p}");
    }
    assert_eq!(app.run("toolbar.removeTool", json!({"tool": "pen"})).unwrap(), json!(before), "not in the toolbar: stays out");
    assert!(app.run("toolbar.addTool", json!({"tool": "pen", "slot": "first"})).unwrap_err().contains("between 0 and"));
    assert!(app.run("toolbar.removeTool", json!({"tool": "star", "group": "yes"})).is_err());
    assert_eq!(slots(&app), before);
    // The Advanced toolbar keeps its own edits.
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    assert_eq!(slots(&app).len(), TOOL_GROUPS.len());
    app.run("toolbar.removeTool", json!({"tool": "selection"})).unwrap();
    assert!(app.ui.toolbar_edits.advanced.is_some() && slot_of(&app, "selection").is_none());
    app.run("window.toolbarAdvanced", json!({})).unwrap();
    assert_eq!(slots(&app)[0], ["magicWand"]);
    // Reset puts the current one back as it ships.
    assert_eq!(app.run("toolbar.reset", json!({})).unwrap(), json!(shipped));
    assert!(app.ui.toolbar_edits.basic.is_none() && app.ui.toolbar_edits.advanced.is_some());
    // An edit that gives back the shipped toolbar forgets the edits.
    app.run("toolbar.addTool", json!({"tool": "artboard"})).unwrap();
    app.run("toolbar.removeTool", json!({"tool": "artboard"})).unwrap();
    assert!(app.ui.toolbar_edits.basic.is_none());
    // Everything out, then a tool back: it starts its own category.
    for tool in shipped.iter().flatten() {
        app.run("toolbar.removeTool", json!({"tool": tool})).unwrap();
    }
    assert!(slots(&app).is_empty());
    app.run("toolbar.addTool", json!({"tool": "pen"})).unwrap();
    assert_eq!(crate::toolbar::slots(&app), [(Some("Draw"), vec!["pen"])]);
}

/// `window.toolbarAdvanced` is checked by its `advanced` param against the Tools panel's layout, by
/// the layout alone without one (Window › Toolbars › Advanced), and never with a param the command
/// rejects.
#[test]
fn the_advanced_item_is_checked_by_its_layout_param() {
    let mut app = app();
    for advanced in [false, true] {
        app.run("window.toolbarAdvanced", json!({ "advanced": advanced })).unwrap();
        let checked = |p: Value| crate::menus::checked(&app, "window.toolbarAdvanced", &p);
        assert_eq!(checked(json!({})), Some(advanced), "no param follows the layout");
        assert_eq!(checked(json!({ "advanced": null })), Some(advanced), "null is no param");
        assert_eq!(checked(json!({ "advanced": advanced })), Some(true), "the layout shown");
        assert_eq!(checked(json!({ "advanced": !advanced })), Some(false), "the other layout");
        assert_eq!(checked(json!({ "advanced": "true" })), Some(false), "a param the command rejects");
        assert!(app.run("window.toolbarAdvanced", json!({ "advanced": "true" })).is_err());
        assert_eq!(app.ui.toolbar_advanced, advanced, "a rejected param leaves the layout");
    }
}

/// A toolbar edited and saved before the Trim at Crossings Tool joined the Scissors group keeps
/// its saved layout: the tool stays in the drawer until Reset Toolbar or a drag adds it.
#[test]
fn a_saved_toolbar_without_trim_at_crossings_keeps_its_layout() {
    let mut app = app();
    let trim = vectorcraft_tools::addons::trim::ID;
    let saved = ToolbarCategory { name: Some("Draw".into()), slots: vec![["eraser", "scissors", "knife"].iter().map(|id| id.to_string()).collect()] };
    app.ui.toolbar_edits = ToolbarEdits { basic: Some(vec![saved]), ..Default::default() };
    *app.ui = std::mem::take(&mut app.ui).sanitized();
    assert_eq!(slots(&app), [["eraser", "scissors", "knife"]]);
    assert!(slot_of(&app, trim).is_none());
    app.run("toolbar.reset", json!({})).unwrap();
    let slot = slot_of(&app, "scissors").map(|i| slots(&app)[i].clone());
    assert!(slot.is_some_and(|s| s.contains(&trim)), "Reset Toolbar adds it");
}

/// Whether the button inside the toolbar called Mine whose name is `name` is pressed, by the toggled or selected state
/// it reports, as a whole app frame at `time` draws it; the names of the toolbar's nodes when no such button is drawn
/// or it reports neither state.
fn mine_pressed(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64, name: &str) -> Result<bool, Vec<String>> {
    frame(app, ctx, time, vec![]);
    let input = RawInput { time: Some(time + 0.05), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)), ..Default::default() };
    let out = crate::testing::app_frame(app, ctx, input);
    let nodes: Vec<_> = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default().into_iter().map(|(_, n)| n).collect();
    let rect = |n: &egui::accesskit::Node| n.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
    let bar = nodes.iter().filter(|n| n.label() == Some("Mine")).filter_map(rect).max_by(|a, b| a.area().total_cmp(&b.area()));
    let inside: Vec<_> =
        nodes.iter().filter(|n| n.label() != Some("Mine") && bar.zip(rect(n)).is_some_and(|(bar, r)| bar.contains(r.center()))).collect();
    inside
        .iter()
        .find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some(name))
        .and_then(|n| match (n.toggled(), n.is_selected()) {
            (None, None) => None,
            (toggled, selected) => Some(toggled == Some(egui::accesskit::Toggled::True) || selected == Some(true)),
        })
        .ok_or_else(|| inside.iter().filter_map(|n| n.label().map(str::to_string)).collect())
}

/// A Show or Hide command's button on a toolbar made with New Toolbar, with its icon or a label of its own, is pressed
/// while its view shows and not while it is hidden.
#[test]
fn a_show_or_hide_button_is_pressed_while_its_view_shows() {
    let mut app = app();
    let ctx = ctx();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    app.run("toolbar.addCommand", json!({"command": "view.rulers", "toolbar": "Mine"})).unwrap();
    // Properties' own Rulers button is left out, so only the toolbar's button shows the rulers' state.
    if crate::panel_docking::visible(&app, "properties") {
        app.run("window.panel.close", json!({"panel": "properties"})).unwrap();
    }
    assert!(!crate::panel_docking::visible(&app, "properties"));
    app.ui.view.rulers = true;
    // The button is named after the command's catalog label in both states.
    assert_eq!(mine_pressed(&mut app, &ctx, 0.0, "Show Rulers"), Ok(true), "pressed while the rulers show");
    app.run("view.rulers", json!({})).unwrap();
    assert_eq!(mine_pressed(&mut app, &ctx, 1.0, "Show Rulers"), Ok(false), "not pressed while they are hidden");
    // A button with a label of its own shows the label in place of the icon, and the same state.
    app.run("toolbar.renameCommand", json!({"command": "view.rulers", "toolbar": "Mine", "label": "Rul"})).unwrap();
    let renamed = "Rul, View › Rulers › Show Rulers";
    assert_eq!(mine_pressed(&mut app, &ctx, 2.0, renamed), Ok(false), "a renamed button is not pressed while they are hidden");
    app.run("view.rulers", json!({})).unwrap();
    assert_eq!(mine_pressed(&mut app, &ctx, 3.0, renamed), Ok(true), "a renamed button is pressed while they show");
}

/// A command button shows its command's label, without the ellipsis, and a click runs what the
/// command's menu item runs. While that item would be dimmed, the button is dimmed too and a click
/// runs nothing.
#[test]
fn a_command_button_runs_its_command_and_is_dimmed_while_it_cannot() {
    let mut app = VectorcraftApp::new(vectorcraft_testkit::fixtures::Fixture::Multi.session(), Default::default());
    let ctx = ctx();
    app.run("window.toolbar.new", json!({"name": "Mine"})).unwrap();
    for c in ["object.group", "object.path.cleanUp"] {
        app.run("toolbar.addCommand", json!({"command": c, "toolbar": "Mine"})).unwrap();
    }
    let undo = |app: &VectorcraftApp| app.session.active().map_or(0, |d| d.history.undo.len());
    app.run("select.set", json!({"ids": []})).unwrap();
    let (at, off) = mine_button(&mut app, &ctx, 0.0, "Group").expect("the button shows Group");
    assert!(off, "dimmed with nothing selected");
    let before = undo(&app);
    click(&mut app, &ctx, 1.0, at.center());
    assert_eq!(undo(&app), before, "a dimmed button runs nothing");
    app.run("select.all", json!({})).unwrap();
    let (at, off) = mine_button(&mut app, &ctx, 2.0, "Group").expect("the button shows Group");
    assert!(!off, "not dimmed with objects selected");
    click(&mut app, &ctx, 3.0, at.center());
    assert!(undo(&app) > before, "Group ran");
    assert!(mine_button(&mut app, &ctx, 4.0, "Clean Up").is_some(), "the button shows Clean Up");
    assert!(mine_button(&mut app, &ctx, 4.5, "Clean Up…").is_none(), "without the ellipsis");
}
