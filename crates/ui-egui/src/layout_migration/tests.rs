use super::*;
use crate::VectorcraftApp;
use serde_json::json;

include!("../tests/support/layout_migration/tests.rs");

/// `ui.json` as VectorCraft 0.16 (8bf090b25) saved it after: Swatches moved below Layers;
/// Color, then Stroke onto it, floated; Gradient floated with Transparency below it (a set);
/// Align floated and collapsed; Pathfinder floated with Transform below it, the set docked as
/// column 1; Libraries docked on the icon column; Symbols moved beside Swatches, then closed
/// (0.16 then showed it in the icon column again);
/// Swatches collapsed to its tab; the dock widened to 380; saved as workspace "Migration Test".
const SAVED_BY_0_16: &str = include_str!("../../tests/fixtures/ui-before-canvas-layout.json");
/// The panels as VectorCraft 0.27.0 (afcec8a0331) saved them with Libraries, Brushes, Symbols and Variables closed: the
/// `ui.dock` table of its config.toml as JSON. TOML has no null, so a height that is not set is left out.
const SAVED_BY_0_27: &str = include_str!("../../tests/fixtures/ui-0.27-layout.json");
/// Preferences as the production app saves them, with Tools on the right, toolbars and strips.
const PRODUCTION_TOOLBARS: &str = include_str!("../../tests/fixtures/ui-production-toolbars.json");

/// The file's `dock_tab_order`, which its workspace records convert with.
fn tab_order(saved: &Value) -> Vec<DockTab> {
    serde_json::from_value(saved["dock_tab_order"].clone()).unwrap_or_default()
}

/// Whether the workspace `name` is kept.
fn has_workspace(ui: &UiState, name: &str) -> bool {
    crate::workspaces::names(ui).iter().any(|n| n == name)
}

/// The columns of the dock at `side` of a valid workspace.
fn dock(workspace: &Workspace<String>, side: DockEdge) -> &[Column<String>] {
    fn find(node: &Node<String>, side: DockEdge) -> Option<&[Column<String>]> {
        match node {
            Node::Dock { side: at, columns, .. } if *at == side => Some(columns),
            Node::Split { first, second, .. } => find(first, side).or_else(|| find(second, side)),
            _ => None,
        }
    }
    workspace.validate().unwrap();
    workspace.layout().root.as_ref().and_then(|root| find(root, side)).unwrap_or_default()
}

fn groups(column: &Column<String>) -> Vec<Vec<&str>> {
    column.groups.iter().map(|g| g.panels.iter().map(String::as_str).collect()).collect()
}

fn window_groups(window: &Floating<String>) -> Vec<Vec<&str>> {
    window.groups().iter().map(|g| g.panels.iter().map(String::as_str).collect()).collect()
}

#[test]
fn a_layout_saved_before_the_canvas_joined_keeps_its_arrangement() {
    let saved: Value = serde_json::from_str(SAVED_BY_0_16).unwrap();
    let read = read(&saved);
    assert!(read.intact && read.converted);
    let ui = read.ui;
    let workspace = &ui.dock_workspace;
    let columns = dock(workspace, DockEdge::End);
    assert_eq!(columns.len(), 3, "{columns:#?}");

    let main = &columns[0];
    assert_eq!(groups(main), [vec!["properties", "layers"], vec!["swatches"]]);
    assert_eq!(main.groups[0].active, 1, "Layers in front");
    assert!(main.groups[1].minimized, "Swatches collapsed to its tab");
    assert!(!main.groups[0].minimized && !main.iconic);
    assert_eq!(main.width, Some(380.0), "dock width");

    let icons = &columns[1];
    assert!(icons.iconic);
    assert_eq!(groups(icons)[0], ["libraries"], "dropped on the icon column, at its head");
    let iconic: Vec<&str> = groups(icons).concat();
    assert!(iconic.contains(&"colorGuide") && iconic.contains(&"brushes") && iconic.contains(&"variables"));
    assert!(groups(icons).contains(&vec!["brushes", "symbols", "patternOptions"]), "closed Symbols in its icon row");
    for elsewhere in ["swatches", "color", "stroke", "gradient", "transparency", "align", "pathfinder", "transform"] {
        assert!(!iconic.contains(&elsewhere), "{elsewhere} has a place of its own");
    }

    let docked = &columns[2];
    assert_eq!(groups(docked), [vec!["pathfinder"], vec!["transform"]], "set docked as a column");
    assert!(!docked.iconic);

    floating_windows_keep_their_places(workspace.layout());

    // Symbols is in the icon column, and the floating panels came from it: none keeps a
    // place in the dock to go back to.
    assert!(workspace.hidden().is_empty() && workspace.floated().is_empty(), "{:?} {:?}", workspace.hidden(), workspace.floated());

    // The saved workspace carries the same arrangement as the top level.
    assert!(has_workspace(&ui, "Migration Test"));
    let (record, _) = legacy_layout(&saved["custom_workspaces"][0], &tab_order(&saved));
    assert_eq!(record.layout(), workspace.layout());
    assert_eq!(record.hidden(), workspace.hidden());
}

/// The three floating windows of the migrated layout.
fn floating_windows_keep_their_places(layout: &Layout<String>) {
    assert_eq!(layout.floating.len(), 3);
    let color = &layout.floating[0];
    assert_eq!(window_groups(color), [vec!["color", "stroke"]]);
    assert_eq!(color.groups()[0].active, 1, "Stroke in front");
    assert_eq!(color.rect, Rect::from_min_size(pos2(300.0, 120.0), vec2(300.0, 400.0)));
    let set = &layout.floating[1];
    assert_eq!(window_groups(set), [vec!["gradient"], vec!["transparency"]], "floating set");
    assert_eq!((set.rect.min, set.rect.width()), (pos2(640.0, 100.0), 300.0));
    assert!(!set.column.iconic);
    let align = &layout.floating[2];
    assert_eq!(window_groups(align), [vec!["align"]]);
    assert!(align.column.iconic, "collapsed floating group");
    assert_eq!(align.rect.min, pos2(300.0, 560.0));
}

/// Attributes and Action Studio, which the default layout of 0.27.0 left out, join their groups, and the selected panels stay
/// in front: also Info, which moves one place on when Action Studio goes before it.
#[test]
fn a_layout_saved_by_0_27_shows_the_same_panels() {
    let fronts = |ui: &UiState| -> Vec<(String, Vec<String>)> {
        let groups = dock(&ui.dock_workspace, DockEdge::End).iter().flat_map(|column| &column.groups);
        groups.map(|group| (group.panels[group.active].clone(), group.panels.clone())).collect()
    };
    for (selected, at) in [("history", 0), ("info", 2)] {
        let mut file: Value = serde_json::from_str(SAVED_BY_0_27).unwrap();
        *file.pointer_mut("/dock/layout/root/Split/second/Split/second/Dock/columns/1/groups/7/active").unwrap() = json!(at);
        let read = read(&file);
        assert!(read.intact && !read.converted);
        let mut ui = read.ui;
        let saved = fronts(&ui);
        assert_eq!(saved.len(), 10, "{saved:?}");
        crate::panel_docking::reconcile(&mut ui);
        let loaded = fronts(&ui);
        for (front, _) in &saved {
            let (shown, panels) = loaded.iter().find(|(_, panels)| panels.contains(front)).unwrap();
            assert_eq!(shown, front, "{panels:?}");
        }
        for (new, front) in [("attributes", "appearance"), ("actionStudio", selected)] {
            let (_, panels) = loaded.iter().find(|(shown, _)| shown == front).unwrap();
            assert!(panels.iter().any(|panel| panel == new), "{new} beside {front}: {panels:?}");
        }
    }
}

#[test]
fn a_converted_file_saved_again_has_no_legacy_fields_and_loads_the_same() {
    let saved: Value = serde_json::from_str(SAVED_BY_0_16).unwrap();
    let ui = read(&saved).ui;
    let again = serde_json::to_value(&ui).unwrap();
    let text = again.to_string();
    for key in [
        "floating_panels",
        "docking_icons",
        "docking_collapsed",
        "docking",
        "docking_hidden",
        "toolbar_pos",
        "floating_flyouts",
        "slot_tool",
        "floatingPanels",
        "dockingIcons",
        "dockingCollapsed",
        "dockingHidden",
        "toolbarPos",
        "floatingFlyouts",
        "slotTool",
    ] {
        assert!(!text.contains(&format!("\"{key}\"")), "{key} written");
    }
    let reread = read(&again);
    assert!(reread.intact && !reread.converted);
    assert_eq!(reread.ui.dock_workspace, ui.dock_workspace);
    let ids = |ui: &UiState| ui.dock_workspace.layout().floating.iter().map(|w| w.id).collect::<Vec<_>>();
    assert_eq!(ids(&reread.ui), ids(&ui), "floating windows keep their ids");
}

#[test]
fn a_file_from_before_the_shared_dock_converts_and_remembered_changes_too() {
    let saved = json!({
        "dock_tab": "Libraries", "dock_collapsed": true, "dock_width": 400.0, "workspace": "Essentials",
        "floating_panels": [{"panels": ["layers"], "active": 0, "pos": [10.0, 20.0]}],
        "docking_icons": ["properties"],
        "workspace_changes": [{
            "name": "Essentials", "dockTab": "Layers",
            "floatingPanels": [{"panels": ["swatches", "brushes"], "active": 1, "pos": [50.0, 60.0], "width": 260.0, "collapsed": true}],
        }],
    });
    let ui = read(&saved).ui;
    let workspace = &ui.dock_workspace;
    let columns = dock(workspace, DockEdge::End);
    assert_eq!(groups(&columns[0]), [vec!["libraries"]]);
    assert!(columns[0].iconic, "collapsed dock");
    assert_eq!(columns[0].width, Some(400.0));
    assert_eq!(groups(&columns[1])[0], ["properties"]);
    assert_eq!(window_groups(&workspace.layout().floating[0]), [vec!["layers"]]);
    assert_eq!(workspace.layout().floating[0].rect, Rect::from_min_size(pos2(10.0, 20.0), vec2(300.0, 400.0)));

    let (changed, _) = legacy_layout(&saved["workspace_changes"][0], &tab_order(&saved));
    let columns = dock(&changed, DockEdge::End);
    assert_eq!(groups(&columns[0]), [vec!["properties", "layers", "libraries"]]);
    assert_eq!(columns[0].groups[0].active, 1);
    assert!(!columns[0].iconic);
    assert!(groups(&columns[1]).contains(&vec!["symbols", "patternOptions"]));
    let window = &changed.layout().floating[0];
    assert_eq!(window_groups(window), [vec!["swatches", "brushes"]]);
    assert_eq!(window.groups()[0].active, 1);
    assert!(window.column.iconic);
    assert_eq!(window.rect, Rect::from_min_size(pos2(50.0, 60.0), vec2(260.0, 400.0)));

    // A floating set keeps the heights of its groups.
    let ui = read(&json!({
        "floating_panels": [
            {"panels": ["stroke"], "active": 0, "pos": [0.0, 0.0], "column": 1},
            {"panels": ["gradient"], "active": 0, "pos": [0.0, 0.0], "column": 1},
        ],
        "docking": {"root": {"Tabs": {"panels": ["properties"], "active": 0}}, "floating": [
            {"panels": ["stroke"], "active": 0, "rect": [0.0, 0.0, 300.0, 150.0]},
            {"panels": ["gradient"], "active": 0, "rect": [0.0, 0.0, 300.0, 450.0]},
        ]},
    }))
    .ui;
    let set = &ui.dock_workspace.layout().floating[0];
    assert_eq!(set.groups().iter().map(|g| g.height).collect::<Vec<_>>(), [Some(150.0), Some(450.0)]);
    assert_eq!(set.rect.height(), 600.0);

    // Flags alone describe a layout too: the user's collapsed, widened column survives.
    let read = read(&json!({"dock_tab": "Layers", "dock_collapsed": true, "dock_width": 400.0}));
    assert!(read.converted);
    let columns = dock(&read.ui.dock_workspace, DockEdge::End);
    assert!(columns[0].iconic);
    assert_eq!(columns[0].width, Some(400.0));
    assert_eq!(columns[0].groups[0].active_panel().map(String::as_str), Some("layers"));
}

#[test]
fn unreadable_docking_data_is_dropped_and_reported() {
    let saved: Value = serde_json::from_str(SAVED_BY_0_16).unwrap();
    for (key, value) in [
        ("docking", json!({"root": {"FutureNode": {}}, "floating": []})),
        ("docking_hidden", json!(["malformed"])),
        ("floating_panels", json!([{"panels": "color"}])),
        ("docking_icons", json!(7)),
    ] {
        let mut broken = saved.clone();
        broken[key] = value.clone();
        broken["custom_workspaces"][0]["docking"] = json!(false);
        let read = read(&broken);
        assert!(!read.intact, "{key}");
        assert!(has_workspace(&read.ui, "Migration Test"), "the saved workspace is kept");
        assert!(read.ui.dock_workspace.validate().is_ok(), "{key}: what is left still converts");
    }
    assert!(UiState::read_preferences(b"[1, 2]").is_none());
}

/// Preferences and a workspace that hold panels and settings this version does not have load as if they were not there,
/// and nothing is reported.
#[test]
fn removed_panels_and_settings_are_left_out_without_a_report() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let removed = [("glyphs", "generateImage"), ("navigator", "artcraftLibrary"), ("magicWand", "findReplaceArt")];
    for (panel, _) in removed {
        app.run("window.panel", json!({ "panel": panel })).unwrap();
        assert!(panel_docking::layout_of(&app.ui).contains(&panel.to_string()), "{panel}");
    }
    crate::workspaces::save_as(&mut app.ui, "Studio").unwrap();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    for key in ["dock", "workspaces"] {
        let mut text = saved[key].to_string();
        for (panel, id) in removed {
            text = text.replace(&format!("\"{panel}\""), &format!("\"{id}\""));
            assert!(text.contains(id), "{key}: {id}");
        }
        saved[key] = serde_json::from_str(&text).unwrap();
    }
    saved["artcraft"] = json!({"on": false, "known": "0123456789abcdef"});
    saved["image_trace_enlarge"] = json!(false);

    let read = read(&saved);
    assert!(read.intact && !read.converted && read.unread.is_empty(), "{:?}", read.unread);
    *app.ui = read.ui.sanitized();
    for workspace in [None, Some("Essentials"), Some("Studio")] {
        if let Some(name) = workspace {
            crate::workspaces::switch(&mut app, name).unwrap();
        }
        let layout = panel_docking::layout_of(&app.ui);
        assert!(app.ui.dock_workspace.validate().is_ok() && layout.contains(&CANVAS.to_string()), "{workspace:?}");
        for (_, id) in removed {
            assert!(!layout.contains(&id.to_string()), "{workspace:?}: {id}");
        }
    }
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None));
    let again = serde_json::to_value(&app.ui).unwrap();
    assert!(again.get("artcraft").is_none() && again.get("image_trace_enlarge").is_none());
}

/// A value of an unknown kind or the wrong type gets its default and is reported by its key; every
/// other value, beside it in the same object too, is read.
#[test]
fn an_unreadable_value_resets_only_itself() {
    let read = read(&json!({
        "brightness": "Light",
        "toolbar_compact": "invalid",
        "toolbar_advanced": true,
        "flattener_preview": {"highlight": "futureHighlight", "showOptions": true},
        "strips_hidden_with": {"tools": ["strip"], "layers": 7},
        "window": {"maximized": "yes", "pos": [1, 2], "size": [300.0, 200.0]},
        "recent_files": ["a.svg", 7],
        "recent_keys": {"/home/user/a.svg": 7},
    }));
    let ui = &read.ui;
    assert_eq!((ui.brightness, ui.toolbar_compact, ui.toolbar_advanced), (crate::theme::Brightness::Light, false, true));
    let highlight = UiState::default().flattener_preview.highlight;
    assert_eq!((ui.flattener_preview.highlight, ui.flattener_preview.show_options), (highlight, true));
    assert_eq!(ui.strips_hidden_with, BTreeMap::from([("tools".to_string(), vec!["strip".to_string()])]));
    let window = ui.legacy_window.as_ref().map(|w| (w.pos, w.size, w.maximized));
    assert_eq!(window, Some((Some([1, 2]), [300.0, 200.0], false)), "a position reads beside the size it needs");
    assert!(ui.recent_files.is_empty(), "a list is reset whole");
    assert!(read.intact, "the docking data is untouched");
    let mut unread = read.unread;
    unread.sort_unstable();
    let expected = ["flattener_preview.highlight", "recent_files", "recent_keys", "strips_hidden_with", "toolbar_compact", "window"];
    assert_eq!(unread, expected, "by the settings' names, without the user's");
}

/// A reset docking value changes the layout, so the file is kept as it was, and the values beside it are read.
#[test]
fn an_unreadable_docking_value_keeps_the_file() {
    let read = read(&json!({"dock_width": 400.0, "dock_collapsed": "invalid", "toolbar_compact": "invalid"}));
    assert!(!read.intact);
    let mut unread = read.unread;
    unread.sort_unstable();
    assert_eq!(unread, ["dock_collapsed", "toolbar_compact"]);
    assert_eq!(dock(&read.ui.dock_workspace, DockEdge::End)[0].width, Some(400.0));
}

/// Workspace lists of another type are reported and keep the file; a current workspace of another type is reported.
#[test]
fn workspace_data_of_another_type_is_reported() {
    for (saved, intact, reported) in [
        (json!({"custom_workspaces": {}}), false, vec!["custom_workspaces"]),
        (json!({"workspace_changes": "x", "custom_workspaces": 1}), false, vec!["custom_workspaces", "workspace_changes"]),
        (json!({"workspace": 5, "custom_workspaces": []}), true, vec!["workspace"]),
        (json!({"workspace": null, "custom_workspaces": null, "workspace_changes": null}), true, vec![]),
    ] {
        let read = read(&saved);
        assert_eq!(read.intact, intact, "{saved}");
        assert_eq!(read.unread, reported, "{saved}");
        assert_eq!(crate::workspaces::current_name(&read.ui), "Essentials", "{saved}");
    }
}

/// An object without a value it needs, and with no default for it, is reset whole.
#[test]
fn an_object_that_cannot_be_completed_is_reset_whole() {
    let read = read(&json!({"window": {"pos": [1, 2]}, "toolbar_advanced": true}));
    assert!(read.ui.legacy_window.is_none() && read.ui.toolbar_advanced);
    assert_eq!(read.unread, ["window"]);
}

/// Toolbar edits saved without a version are version 0 still when another of their values is reset,
/// so they are brought up to date.
#[test]
fn a_reset_value_leaves_a_missing_one_beside_it_missing() {
    let read = read(&json!({"toolbar_edits": {"basic": 7}}));
    assert_eq!(read.ui.toolbar_edits.version, 0);
    assert_eq!(read.unread, ["toolbar_edits.basic"]);
}

/// A workspace saved with a value that cannot be read keeps its other settings and its layout.
#[test]
fn an_unreadable_value_of_a_workspace_resets_only_itself() {
    let record = json!({"name": "Mine", "controlBar": true, "rulers": "yes", "dockWidth": 400.0, "dockCollapsed": "yes"});
    let changes = json!({"name": "Mine", "controlBar": true, "statusBar": 7});
    let file = json!({"custom_workspaces": [record, 7], "workspace_changes": [changes]});
    let (workspaces, outcome, unread) = Workspaces::from_legacy(&file, &[]);
    assert!(!outcome.intact, "part of the layout is reset");
    assert_eq!(unread, ["custom_workspaces.rulers", "custom_workspaces", "workspace_changes.statusBar"]);
    assert_eq!(workspaces.set.saved.len(), 1, "a workspace that is not an object is left out");
    let saved = &workspaces.set.saved[0];
    let kept = &workspaces.records[&saved.id];
    assert_eq!((kept.control_bar, kept.rulers), (true, false));
    assert!(workspaces.edited[&saved.id].control_bar && workspaces.edited[&saved.id].status_bar);
    assert_eq!(dock(&saved.layout, DockEdge::End)[0].width, Some(400.0));
}

/// A hand-edited file: unknown and repeated panels, sizes out of range, more groups than any
/// layout holds.
#[test]
fn untrusted_legacy_fields_convert_without_failing() {
    let mut floating: Vec<Value> =
        (0..2000).map(|k| json!({"panels": ["nosuch", "color"], "active": k, "pos": [1e39, -1e39], "column": k % 3})).collect();
    floating.insert(0, json!({"panels": ["stroke"], "active": 99, "pos": [0.0, 0.0], "width": 1e30, "docked": 4000000000u32}));
    let ui = read(&json!({
        "dock_width": -5.0,
        "floating_panels": floating,
        "docking_icons": ["nosuch", "glyphs", "tabs"],
        "docking_collapsed": ["properties", "nosuch"],
        "docking": {"root": {"Tabs": {"panels": ["properties", "properties", "nosuch"], "active": 9}}, "floating": [
            {"panels": ["brushes"], "active": 0, "rect": [0.0, 0.0, 0.0, 0.0]},
            {"panels": ["info"], "active": 0, "rect": [1e39, 1e39, 1e39, 1e39]},
            {"panels": ["navigator"], "active": 0, "rect": [-5.0, 2e6, -1.0, 1e7]},
        ]},
    }))
    .ui;
    let workspace = &ui.dock_workspace;
    let columns = dock(workspace, DockEdge::End);
    assert_eq!(groups(&columns[0]), [vec!["properties"]]);
    assert!(columns[0].groups[0].minimized);
    assert!(columns[0].width.is_some_and(f32::is_finite));
    assert!(groups(&columns[1]).last().is_some_and(|g| g == &["tabs"]), "a panel outside the rows dropped on the icon column");
    let last = columns.last().unwrap();
    assert_eq!(groups(last), [vec!["stroke"]]);
    assert!(last.width.is_some_and(|w| w <= COLUMN_MAX));
    assert_eq!(workspace.layout().floating.len(), 4, "every old window kept");
    assert!(workspace.layout().floating.iter().all(|w| w.rect.is_finite() && w.rect.width() > 0.0 && w.rect.height() > 0.0));
}

#[test]
fn a_production_preferences_file_loads_into_the_same_arrangement() {
    let saved: Value = serde_json::from_str(PRODUCTION_TOOLBARS).unwrap();
    let read = read(&saved);
    assert!(read.converted);
    let ui = read.ui;
    let workspace = &ui.dock_workspace;

    let ids: Vec<u32> = ui.custom_toolbars.iter().map(|t| t.id).collect();
    assert_eq!(ids, [1, 2], "ids in list order, none repeated");

    let end = dock(workspace, DockEdge::End);
    let tools = end.last().unwrap();
    assert_eq!(groups(tools), [vec!["tools"]], "Tools stands on the right");
    assert_eq!(tools.steps, Some(2), "the double toolbar");

    let start = dock(workspace, DockEdge::Start);
    assert_eq!(start.len(), 1);
    assert_eq!(groups(&start[0]), [vec!["toolbar:2"]], "the docked custom toolbar");
    assert_eq!(start[0].steps, Some(2));

    let floating = &workspace.layout().floating;
    let toolbar = floating.iter().find(|w| window_groups(w) == [vec!["toolbar:1"]]).expect("the floating toolbar");
    assert_eq!(toolbar.rect.min, pos2(500.0, 200.0));
    assert_eq!(floating.iter().filter(|w| w.panels().any(|p| p.starts_with("strip:"))).count(), 1, "one torn-off strip");
    assert!(floating.iter().any(|w| window_groups(w) == [vec!["layers"]]), "the floating panel");

    assert!(slot_of("nosuchtool").is_none());
    let slot = slot_of("pen").unwrap();
    assert_eq!(ui.tools_last_used.get(slot).map(String::as_str), Some("addAnchor"));
    assert!(ui.tools_last_used.get(slot_of("selection").unwrap()).is_none());
}

/// An old `slot_tool` entry for a Circle slot is remembered under the key the toolbar reads for it.
#[test]
fn an_old_circle_slot_memory_keys_the_slot_the_toolbar_reads() {
    let memory = slot_memory(&BTreeMap::from([("circle".to_string(), "curvatureCircle".to_string())]));
    assert_eq!(memory.get(crate::toolbar::slot_id("circle")).map(String::as_str), Some("curvatureCircle"));
}

#[test]
fn keep_tools_beside_the_canvas_is_saved_and_off_in_state_saved_without_it() {
    let toolbar = json!({"name": "T", "slots": [["pen"]], "pos": [0.0, 0.0], "dock": 0});
    let tools_at = |workspace: &Workspace<String>| {
        let start = dock(workspace, DockEdge::Start);
        assert_eq!(start.len(), 2, "{start:#?}");
        start.iter().position(|c| groups(c) == [vec!["tools"]]).expect("Tools in the start dock")
    };
    let beside = read(&json!({"tools_beside_canvas": true, "custom_toolbars": [toolbar]})).ui;
    assert_eq!(tools_at(&beside.dock_workspace), 1, "the inner place, next to the canvas");
    let edge = read(&json!({"custom_toolbars": [toolbar]})).ui;
    assert_eq!(tools_at(&edge.dock_workspace), 0, "state saved without the flag keeps Tools at the window's edge");

    let record = json!({"name": "Mine", "toolsBesideCanvas": true, "toolbars": [toolbar]});
    assert_eq!(tools_at(&legacy_layout(&record, &[]).0), 1, "a workspace record keeps the setting");
    let record = json!({"name": "Mine", "toolbars": [toolbar]});
    assert_eq!(tools_at(&legacy_layout(&record, &[]).0), 0);
}
