use craft::menu::Node;

use super::*;
use crate::i18n::LangExt;

include!("../../../ui-egui/src/tests/support/menus/tests.rs");

#[test]
fn discover_rejects_invalid_search_and_selection_parameters() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    let before = app.ui.discover.query.clone();
    for params in
        [json!({}), json!({"query": null}), json!({"query": false}), json!({"query": "rectangle", "unknown": 1}), json!({"query": "a".repeat(1025)})]
    {
        assert!(app.run("help.discover.search", params).is_err());
        assert_eq!(app.ui.discover.query, before);
    }
    for index in [json!(-1), json!(1.5), json!(1000000), json!("0"), Value::Null] {
        assert!(app.run("help.discover.choose", json!({"index": index})).is_err());
    }
    for params in [json!(5), json!("rectangle"), json!([1]), json!(true)] {
        for id in ["help.discover", "help.discover.search", "help.discover.choose", "help.discover.back"] {
            assert!(app.run(id, params.clone()).is_err(), "{id} {params}");
        }
        assert_eq!(app.ui.discover.query, before);
    }
    app.run("help.discover.search", json!({"query": "   "})).unwrap();
    assert!(app.ui.discover.results.is_empty());
    assert!(app.run("help.discover.choose", json!({"index": 0})).is_err());
}

/// A kept command result follows its menu item: Show Grid reads Hide Grid once the grid shows.
#[test]
fn discover_command_results_follow_their_menu_label() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    // Help searches in the window's interface language.
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    let found = app.run("help.discover.search", json!({"query": "view.grid"})).unwrap();
    let index = found["results"].as_array().unwrap().iter().position(|hit| hit["id"] == "view.grid" && hit["path"][0] == "View").unwrap();
    assert_eq!(found["results"][index]["label"], "Show Grid");
    app.run("help.discover.choose", json!({"index": index})).unwrap();
    app.run("view.grid", json!({})).unwrap();
    let back = app.run("help.discover", json!({})).unwrap();
    assert_eq!(back["selected"], index);
    assert_eq!(back["results"][index]["label"], "Hide Grid");
}

/// Outside macOS the window's menu bar has no VectorCraft menu, so Help lists no command under it.
#[test]
fn discover_leaves_out_menus_the_window_does_not_show() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let app_menu: Vec<String> =
        menu_entries(&app).into_iter().filter(|e| e.path.first().is_some_and(|t| t == "VectorCraft")).filter_map(|e| e.command).collect();
    assert!(!app_menu.is_empty());
    for id in app_menu {
        let found = app.run("help.discover.search", json!({"query": id})).unwrap();
        let listed = found["results"].as_array().unwrap().iter().any(|hit| hit["path"][0] == "VectorCraft");
        assert_eq!(listed, cfg!(target_os = "macos"), "{id}: {found}");
    }
}

/// Help finds a tool and a tutorial by its own id, first among its kind, and not by the id of the command that
/// locates every tool or shows every tutorial.
#[test]
fn discover_finds_tools_and_tutorials_by_their_own_ids() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let mut hits = |kind: &str, query: &str| -> Vec<String> {
        let found = app.run("help.discover.search", json!({"query": query})).unwrap();
        let hits = found["results"].as_array().unwrap().iter().filter(|hit| hit["kind"] == kind);
        hits.map(|hit| hit["id"].as_str().unwrap().to_owned()).collect()
    };
    for tool in ["pen", "rectangle", "roundedRectangle"] {
        assert_eq!(hits("tool", tool).first().map(String::as_str), Some(tool));
    }
    for tutorial in crate::panels::learn::catalog::SKILLS.iter().flat_map(|skill| skill.tutorials) {
        assert_eq!(hits("tutorial", tutorial.id).first().map(String::as_str), Some(tutorial.id));
    }
    assert_eq!(hits("tool", "learn.locateTool"), [""; 0]);
    assert_eq!(hits("tutorial", "learn.show"), [""; 0]);
}

/// Help finds a command by the label its menu shows in the UI language, also where the menu names
/// an effect by its own id (Effect › Pathfinder › Add reads Réunion in French).
#[test]
fn discover_finds_commands_by_their_shown_menu_label() {
    // Help searches in the window's interface language.
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let fr = crate::i18n::Lang::from_code("fr").unwrap();
    let shown = crate::i18n::tr_id(fr, "pathfinder.add", "Add");
    assert_ne!(shown, crate::i18n::tr(fr, "Add"));
    crate::i18n::set_current(fr);
    let found = app.run("help.discover.search", json!({"query": shown}));
    let effect = crate::i18n::tr(fr, "Effect").to_string();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let found = found.unwrap();
    let hits = found["results"].as_array().unwrap();
    assert!(
        hits.iter().any(|hit| hit["kind"] == "command"
            && hit["id"].as_str().is_some_and(|id| id.starts_with("effect."))
            && hit["label"] == shown
            && hit["path"][0] == effect),
        "{found}"
    );
}

#[test]
fn help_bar_toggle_is_independent_and_saved_in_workspaces() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(app.ui.help_bar);
    assert_eq!(checked(&app, "window.helpBar", &Value::Null), Some(true));
    assert_eq!(run_ui_command(&mut app, "window.helpBar", &Value::Null).unwrap().unwrap(), json!(false));
    assert!(app.ui.status_bar);
    assert_eq!(checked(&app, "window.helpBar", &Value::Null), Some(false));
    let saved = crate::workspaces::record(&app.ui);
    let saved: crate::workspaces::WorkspaceRecord = serde_json::from_value(serde_json::to_value(saved).unwrap()).unwrap();
    assert!(!saved.help_bar, "the record keeps the Help Bar off");
    // A saved workspace brings its bars back after another workspace changed them.
    crate::workspaces::save_as(&mut app.ui, "Bars").unwrap();
    let other = crate::workspaces::names(&app.ui).into_iter().find(|n| n != "Bars").unwrap();
    crate::workspaces::switch(&mut app, &other).unwrap();
    app.ui.help_bar = true;
    app.ui.status_bar = false;
    crate::workspaces::switch(&mut app, "Bars").unwrap();
    assert!(!app.ui.help_bar && app.ui.status_bar);
    assert_eq!(run_ui_command(&mut app, "window.helpBar", &Value::Null).unwrap().unwrap(), json!(true));
    let legacy: crate::workspaces::WorkspaceRecord = serde_json::from_value(json!({"name":"Old workspace"})).unwrap();
    assert!(legacy.help_bar);
    let restored: crate::state::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert!(restored.help_bar);
    let window = menu_nodes("Window");
    assert!(command_rows(&window).iter().any(|(label, id, _)| (*label, *id) == ("Help Bar", "window.helpBar")));
}

/// Help starts with Search Commands…, the command search's own command, showing its shortcut,
/// then a separator; the menus list it once.
#[test]
fn help_starts_with_search_commands() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let tree = menu_tree();
    let help = &tree.iter().find(|(title, _)| *title == "Help").expect("Help menu").1;
    assert!(
        matches!(&help[0], Node::Item(it) if (it.label.as_str(), it.command.id.as_str()) == ("Search Commands…", "help.commandPalette")),
        "{:?}",
        help[0]
    );
    assert!(matches!(help[1], Node::Separator), "{:?}", help[1]);
    assert!(enabled(&app, "help.commandPalette"));
    crate::tests_synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    assert!(shortcut_of(&app, "help.commandPalette").is_some(), "the search's shortcut shows next to the item");
    fn count(nodes: &[Node]) -> usize {
        nodes
            .iter()
            .map(|n| match n {
                Node::Item(it) if it.command.id == "help.commandPalette" => 1,
                Node::Submenu { children, .. } => count(children),
                _ => 0,
            })
            .sum()
    }
    assert_eq!(tree.iter().map(|(_, children)| count(children)).sum::<usize>(), 1);
}

/// Effect menu rows follow the same target as effect application, including layer targeting.
#[test]
fn effect_menu_follows_the_appearance_target() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.last_effect = Some(("blur.gaussian".into(), json!({})));

    let states = |app: &VectorcraftApp| {
        let rows = menu_entries(app);
        let is_on = |command, effect: Option<&str>| {
            rows.iter()
                .find(|row| row.command.as_deref() == Some(command) && effect.is_none_or(|id| row.params["effect"] == id))
                .expect("a top-level Effect menu entry")
                .enabled
        };
        [
            is_on("effect.apply", Some("addon.color.invert")),
            is_on("effect.dialog", Some("blur.gaussian")),
            is_on("effect.applyLast", None),
            is_on("effect.last", None),
            is_on("ui.effectGalleryDialog", None),
        ]
    };
    assert_eq!(states(&app), [false; 5], "an empty selection has no effect target");

    let layer = app.run("layer.new", json!({"name": "Empty target"})).unwrap()["id"].clone();
    app.run("layer.target", json!({"id": layer})).unwrap();
    assert!(app.session.doc().unwrap().selection.objects.is_empty(), "the target is a layer without selected objects");
    assert_eq!(states(&app), [true; 5], "targeting a layer makes the effects available");

    let art = app.run("shape.rectangle", json!({"x": 12, "y": 15, "width": 40, "height": 25})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [art]})).unwrap();
    assert_eq!(states(&app), [true; 5], "ordinary artwork can take effects");
}

/// Type › Optical Margin Alignment runs `type.opticalMarginAlignment`, needs a selection, and
/// is checked while the selected type has it on. Its check, and Type Orientation's, read the
/// type inside a selected group too.
#[test]
fn optical_margin_alignment_is_a_checked_type_menu_item() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let ids = ids_labelled(&menu_nodes("Type"), "Optical Margin Alignment");
    assert_eq!(ids, ["type.opticalMarginAlignment"]);
    let id = "type.opticalMarginAlignment";
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    assert!(!enabled(&app, id));
    let text = app.run("text.create", json!({"x": 10, "y": 10, "text": "“Hi”"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    assert!(enabled(&app, id));
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true));
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    // With the type in a selected group, the checks show the type the commands change.
    app.run("object.group", json!({})).unwrap();
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true));
    app.run("type.orientation.vertical", json!({})).unwrap();
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(true));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
}

/// Type › Dynamic Text runs `type.dynamicText`, is enabled for point type and for type on a path
/// and area type that are in no thread, and is checked while the selected type has it on.
#[test]
fn dynamic_text_is_a_checked_type_menu_item() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let ids = ids_labelled(&menu_nodes("Type"), "Dynamic Text");
    assert_eq!(ids, ["type.dynamicText"]);
    let id = "type.dynamicText";
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    assert!(!enabled(&app, id));
    let point = app.run("text.create", json!({"x": 10, "y": 10, "text": "Point"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [point]})).unwrap();
    assert!(enabled(&app, id), "point type, which it turns into area type with Block on");
    assert_eq!(checked(&app, id, &Value::Null), Some(false), "point type");
    let path = app.run("path.create", json!({"d": "M60 150 L340 150"})).unwrap()["id"].clone();
    let t = app.run("text.createInPath", json!({"path": path, "mode": "onPath", "text": "Along", "at": [60, 150]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [t]})).unwrap();
    assert!(enabled(&app, id));
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true));
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    let frame = app.run("shape.rectangle", json!({"x": 60, "y": 200, "width": 200, "height": 100})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [t, frame]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    app.run("select.set", json!({"ids": [t]})).unwrap();
    assert!(!enabled(&app, id), "type on a path in a thread");
    // Area type takes Block, and the item is checked while it is on.
    let area = app.run("text.create", json!({"x": 10, "y": 400, "text": "Block", "area": {"width": 100, "height": 50}})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [area]})).unwrap();
    assert!(enabled(&app, id), "area type");
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true));
    // Point type first: unchecked, as the item turns it on.
    app.run("select.set", json!({"ids": [point, area]})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(false), "point type first");
    app.run(id, json!({})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true), "both on");
}

/// Type › Size ends with a separator and Other…, which runs `type.highlightFontSize`: dimmed
/// without a document, enabled with one, for the selected type or new type, and never checked.
#[test]
fn type_size_ends_with_other() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let id = "type.highlightFontSize";
    assert!(!enabled(&app, id), "no document");
    app.run("file.new", json!({})).unwrap();
    let type_menu = menu_nodes("Type");
    let items = submenu_nodes(&type_menu, "Size").unwrap_or_default();
    let n = items.len();
    assert!(n > 2, "{n} items");
    assert!(matches!(items[n - 2], Node::Separator), "a separator comes before Other…");
    assert!(
        matches!(&items[n - 1], Node::Item(it) if it.label == "Other…" && it.command.id == id && it.command.params.is_null()),
        "Other… comes last"
    );
    assert!(items[..n - 2].iter().all(|i| matches!(i, Node::Item(it) if it.command.id == "text.setStyle")), "the sizes come first");
    assert!(enabled(&app, id), "nothing selected");
    let path = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [path]})).unwrap();
    assert!(enabled(&app, id), "a path selected");
    let text = app.run("text.create", json!({"x": 10, "y": 100, "text": "Size"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    assert!(enabled(&app, id), "type selected");
    assert_eq!(checked(&app, id, &Value::Null), None);
}

/// Type › Dynamic Text Presets › Circle, Arch and Bow run `type.dynamicTextPreset` with their
/// preset, enabled for point type and type on a path but not for area type alone.
#[test]
fn dynamic_text_presets_are_a_type_submenu() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let type_menu = menu_nodes("Type");
    let items: Vec<(&str, &str, Value)> = command_rows(submenu_nodes(&type_menu, "Dynamic Text Presets").unwrap_or_default())
        .into_iter()
        .map(|(label, id, params)| (label, id, params.clone()))
        .collect();
    let id = "type.dynamicTextPreset";
    assert_eq!(items, [("Circle", id, json!({"preset": "circle"})), ("Arch", id, json!({"preset": "arch"})), ("Bow", id, json!({"preset": "bow"}))]);
    assert!(!enabled(&app, id));
    let area = app.run("text.create", json!({"x": 10, "y": 200, "text": "Area", "area": {"width": 100, "height": 50}})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [area]})).unwrap();
    assert!(!enabled(&app, id), "area type");
    let point = app.run("text.create", json!({"x": 10, "y": 10, "text": "Point"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [point]})).unwrap();
    assert!(enabled(&app, id));
    app.run(id, json!({"preset": "arch"})).unwrap();
    // Now type on a path with Dynamic Text on, so Type › Dynamic Text is checked.
    assert!(enabled(&app, id));
    assert_eq!(checked(&app, "type.dynamicText", &Value::Null), Some(true));
}

#[test]
fn type_orientation_menu_unchecked_for_three_object_mixed_selections() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let v0 = app.run("text.create", json!({"x": 10, "y": 40, "text": "v0", "vertical": true})).unwrap()["id"].clone();
    let h1 = app.run("text.create", json!({"x": 10, "y": 80, "text": "h1"})).unwrap()["id"].clone();
    let h2 = app.run("text.create", json!({"x": 10, "y": 120, "text": "h2"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [v0.clone(), h1.clone(), h2.clone()]})).unwrap();
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(false));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
    let h0 = app.run("text.create", json!({"x": 10, "y": 160, "text": "h0"})).unwrap()["id"].clone();
    let v1 = app.run("text.create", json!({"x": 10, "y": 200, "text": "v1", "vertical": true})).unwrap()["id"].clone();
    let v2 = app.run("text.create", json!({"x": 10, "y": 240, "text": "v2", "vertical": true})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [h0.clone(), v1.clone(), v2.clone()]})).unwrap();
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(false));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
    app.run("select.set", json!({"ids": [v0.clone(), v1.clone(), v2.clone()]})).unwrap();
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(true));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
}

/// #4542: Edit › Color Settings… and Assign Profile… show the Separations Preview panel, which
/// isn't in an icon column, and leave it showing when it already does.
#[test]
fn color_settings_and_assign_profile_show_the_separations_panel() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let shown = |app: &VectorcraftApp| checked(app, "window.panel", &json!({"panel": "separations"})).unwrap();
    assert!(!shown(&app));
    for id in ["edit.colorSettings", "edit.colorSettings", "edit.assignProfile"] {
        app.run(id, json!({})).unwrap();
        assert!(shown(&app), "{id} shows the panel");
    }
}

/// Edit › Refresh Monitor Profile, after Assign Profile…, asks the desktop app's next frame to read
/// the display's profile; it is off and refused with the preference off or nothing to read it.
#[test]
fn refresh_monitor_profile_asks_for_a_reading_of_the_display_profile() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let entries = menu_entries(&app);
    let at = |label: &str| entries.iter().position(|e| e.label == label && e.path == ["Edit"]);
    assert_eq!(at("Refresh Monitor Profile"), at("Assign Profile…").map(|i| i + 1));
    let e = &entries[at("Refresh Monitor Profile").unwrap()];
    assert_eq!((e.command.as_deref(), e.shortcut.as_str()), (Some("view.refreshMonitorProfile"), ""));
    // Nothing reads the display's profile (the web build, tests).
    assert!(!enabled(&app, "view.refreshMonitorProfile"));
    assert_eq!(app.run("view.refreshMonitorProfile", json!({})).unwrap_err(), "this build doesn't read display profiles");
    app.display_profile.attach_reader();
    assert!(enabled(&app, "view.refreshMonitorProfile"));
    assert_eq!(app.run("view.refreshMonitorProfile", json!({})).unwrap(), json!({"requested": true}));
    assert!(app.display_profile.take_request());
    // With the preference off nothing is asked for.
    app.session.prefs.monitor_profile_display = false;
    assert!(!enabled(&app, "view.refreshMonitorProfile"));
    assert_eq!(app.run("view.refreshMonitorProfile", json!({})).unwrap_err(), "turn on Use Monitor Profile for Canvas first");
    assert!(!app.display_profile.read_requested());
}

#[test]
fn saved_views_store_and_restore_the_view() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    {
        let v = app.view_mut().unwrap();
        v.zoom = 3.0;
        v.center = craft_geom::Point::new(120.0, 80.0);
    }
    app.run("view.saved.new", json!({"name": "Detail"})).unwrap();
    assert!(enabled(&app, "view.goto1") && !enabled(&app, "view.goto2"));
    assert_eq!(dynamic_label(&app, "view.goto1", ""), "Detail");
    app.view_mut().unwrap().zoom = 0.5;
    app.run("view.goto1", json!({})).unwrap();
    let v = app.view().unwrap();
    assert_eq!((v.zoom, v.center.x, v.center.y), (3.0, 120.0, 80.0));
    // Unused slots stay out of the menu listing agents see.
    assert!(!menu_entries(&app).iter().any(|e| e.command.as_deref() == Some("view.goto2")));
}

/// `view.setZoom` refuses a zoom of 0 or less and leaves the view as it was; a zoom above 0 past
/// the range is clamped.
#[test]
fn set_zoom_refuses_a_zoom_of_zero_or_less() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.run("view.setZoom", json!({"zoom": 200, "center": [10, 20]})).unwrap();
    let before = app.view().map(|v| (v.zoom, v.center)).unwrap();
    for params in [json!({"zoom": 0}), json!({"zoom": -50, "center": [0, 0]})] {
        assert_eq!(app.run("view.setZoom", params.clone()).unwrap_err(), "`zoom` must be a percentage above 0", "{params}");
        assert_eq!(app.view().map(|v| (v.zoom, v.center)).unwrap(), before, "{params}");
    }
    let zoom_at = |app: &mut VectorcraftApp, percent: f64| {
        app.run("view.setZoom", json!({ "zoom": percent })).unwrap();
        app.view().unwrap().zoom
    };
    let (tiny, small) = (zoom_at(&mut app, 0.001), zoom_at(&mut app, 1.0));
    assert!(tiny > 0.0 && tiny == small, "both clamp to the smallest zoom: {tiny} {small}");
    let (huge, large) = (zoom_at(&mut app, 1.0e9), zoom_at(&mut app, 1.0e8));
    assert!(huge > small && huge == large, "both clamp to the largest zoom: {huge} {large}");
}

/// Effect › 3D and Materials › 3D (Classic) › Extrude & Bevel (Classic)… opens its effect dialog,
/// after Materials…, and nowhere else.
#[test]
fn classic_extrude_bevel_is_in_the_3d_classic_submenu() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let entries = menu_entries(&app);
    let classic: Vec<_> = entries.iter().filter(|e| e.params.get("effect").and_then(Value::as_str) == Some("threeD.classicExtrude")).collect();
    assert_eq!(classic.len(), 1, "listed once");
    let e = classic[0];
    assert_eq!(e.path, ["Effect", "3D and Materials", "3D (Classic)"]);
    assert_eq!((e.label.as_str(), e.command.as_deref()), ("Extrude & Bevel (Classic)…", Some("effect.dialog")));
    let at = |label: &str| entries.iter().position(|x| x.label == label && x.path.get(1).is_some_and(|p| p == "3D and Materials"));
    assert!(at("Materials…").unwrap() < at("Extrude & Bevel (Classic)…").unwrap());
}

/// Effect › 3D and Materials › 3D (Classic) › Revolve (Classic)… opens its effect dialog, after
/// Extrude & Bevel (Classic)…, and nowhere else.
#[test]
fn classic_revolve_is_in_the_3d_classic_submenu() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let entries = menu_entries(&app);
    let classic: Vec<_> = entries.iter().filter(|e| e.params.get("effect").and_then(Value::as_str) == Some("threeD.classicRevolve")).collect();
    assert_eq!(classic.len(), 1, "listed once");
    let e = classic[0];
    assert_eq!(e.path, ["Effect", "3D and Materials", "3D (Classic)"]);
    assert_eq!((e.label.as_str(), e.command.as_deref()), ("Revolve (Classic)…", Some("effect.dialog")));
    let at = |label: &str| entries.iter().position(|x| x.label == label && x.path.get(1).is_some_and(|p| p == "3D and Materials"));
    assert!(at("Extrude & Bevel (Classic)…").unwrap() < at("Revolve (Classic)…").unwrap());
}

/// Effect › 3D and Materials › 3D (Classic) › Rotate (Classic)… opens its effect dialog, after
/// Revolve (Classic)…, and nowhere else.
#[test]
fn classic_rotate_is_in_the_3d_classic_submenu() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let entries = menu_entries(&app);
    let classic: Vec<_> = entries.iter().filter(|e| e.params.get("effect").and_then(Value::as_str) == Some("threeD.classicRotate")).collect();
    assert_eq!(classic.len(), 1, "listed once");
    let e = classic[0];
    assert_eq!(e.path, ["Effect", "3D and Materials", "3D (Classic)"]);
    assert_eq!((e.label.as_str(), e.command.as_deref()), ("Rotate (Classic)…", Some("effect.dialog")));
    let at = |label: &str| entries.iter().position(|x| x.label == label && x.path.get(1).is_some_and(|p| p == "3D and Materials"));
    assert!(at("Revolve (Classic)…").unwrap() < at("Rotate (Classic)…").unwrap());
}

#[test]
fn graph_menu_requires_a_live_graph_and_explicit_ids_still_work() {
    let mut app = app_with_a_rectangle();
    let rectangle = app.session.active().unwrap().selection.objects[0];
    let commands = ["graph.setData", "graph.setType", "graph.column", "graph.marker"];
    assert!(commands.iter().all(|id| !enabled(&app, id)));
    assert!(enabled(&app, "graph.design"));

    let graph = app.run("graph.create", json!({"type": "column", "x": 100, "y": 100, "width": 200, "height": 120})).unwrap();
    let graph = vectorcraft_doc::NodeId(graph["id"].as_u64().unwrap());
    let state = app.session.active().unwrap();
    let member = state.doc.node(graph).unwrap().children().unwrap()[0].id;
    assert!(commands.iter().all(|id| enabled(&app, id)));
    app.run("select.set", json!({"ids": [member.0]})).unwrap();
    assert!(commands.iter().all(|id| enabled(&app, id)));
    app.run("select.none", json!({})).unwrap();
    assert!(commands.iter().all(|id| !enabled(&app, id)));

    app.run("select.set", json!({"ids": [rectangle.0]})).unwrap();
    let data = app.session.execute("graph.setData", &json!({"id": graph.0})).unwrap();
    assert!(data["csv"].is_string());
    assert_eq!(app.session.active().unwrap().selection.objects, [rectangle]);
}

/// The File menu and the canvas menu list Export Selection as Multiple Assets… directly under Export Selection…. The
/// canvas menu lists neither with nothing selected.
#[test]
fn export_selection_as_multiple_assets_follows_export_selection() {
    let follows = |nodes: &[Node]| {
        nodes.windows(2).any(|pair| {
            command_rows(pair)
                .iter()
                .map(|(label, id, _)| (*label, *id))
                .eq([("Export Selection…", "file.exportSelection"), ("Export Selection as Multiple Assets…", "file.exportSelectionMultiple")])
        })
    };
    assert!(follows(&menu_nodes("File")));
    let mut app = app_with_a_rectangle();
    assert!(follows(&context_items(&app)));
    app.run("select.none", json!({})).unwrap();
    let nodes = context_items(&app);
    assert!(command_rows(&nodes).iter().all(|(_, id, _)| !id.starts_with("file.exportSelection")));
}

/// `prefs.list` names the File menu's Export Selection as Multiple Assets… as the control of `exportSelectionPerObject`.
#[test]
fn the_control_of_the_per_object_preference_is_the_file_menus_item() {
    let file = menu_nodes("File");
    let label = command_rows(&file).into_iter().find(|(_, id, _)| *id == "file.exportSelectionMultiple").map(|(label, ..)| label);
    let list = vectorcraft_engine::Session::new().execute("prefs.list", &json!({})).unwrap();
    let row = list.as_array().unwrap().iter().find(|row| row["key"] == "exportSelectionPerObject").expect("listed");
    assert_eq!(row["control"].as_str(), label.map(|label| format!("File › {label}")).as_deref());
    assert!(label.is_some());
}

/// Edit › Undo and Edit › Redo name a step named after a style as the History panel lists it:
/// the template's translation with the style's name in it.
#[test]
fn undo_and_redo_name_a_style_step_around_the_style_name() {
    let mut app = app_with_a_rectangle();
    let text = app.run("text.create", json!({"x": 0, "y": 40, "text": "Hello"})).unwrap()["id"].clone();
    app.run("charStyle.new", json!({"name": "Brush"})).unwrap();
    app.run("charStyle.apply", json!({"name": "Brush", "id": text})).unwrap();
    let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
    crate::i18n::set_current(ja);
    let step = |template: &str| {
        let applied = crate::i18n::fmt(crate::i18n::tr(ja, "Apply {name}"), &[("name", "Brush")]);
        crate::i18n::fmt(crate::i18n::tr(ja, template), &[("name", &applied)])
    };
    assert_eq!(display_label(&app, "edit.undo", "Undo"), step("Undo {name}"));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(display_label(&app, "edit.redo", "Redo"), step("Redo {name}"));
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(display_label(&app, "edit.redo", "Redo"), "Redo Apply Brush");
}

#[test]
fn saved_selections_are_listed_at_the_bottom_of_the_select_menu() {
    let mut app = app_with_a_rectangle();
    app.run("shape.ellipse", json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap();
    // Nothing saved: no slot is listed or enabled.
    assert!(!enabled(&app, "select.recall1"));
    assert!(!menu_entries(&app).iter().any(|e| e.command.as_deref() == Some("select.recall1")));
    app.run("select.save", json!({"name": "Ellipse"})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("select.all", json!({})).unwrap();
    app.run("select.save", json!({"name": "Everything"})).unwrap();
    assert!(enabled(&app, "select.recall1") && enabled(&app, "select.recall2") && !enabled(&app, "select.recall3"));
    assert_eq!(dynamic_label(&app, "select.recall2", "Saved Selection"), "Everything");
    // A name is shown as it is, not translated.
    assert_eq!(display_label(&app, "select.recall2", "Saved Selection"), "Everything");
    assert!(menu_entries(&app).iter().any(|e| e.command.as_deref() == Some("select.recall2")));
    assert!(!menu_entries(&app).iter().any(|e| e.command.as_deref() == Some("select.recall3")));
    // Choosing one selects its objects again.
    app.run("select.none", json!({})).unwrap();
    let r = app.run("select.recall2", json!({})).unwrap();
    assert!(r["count"].as_u64().unwrap() >= 1);
    assert_eq!(app.session.active().unwrap().selection.len(), 2);
    // A deleted selection's slot leaves the menus.
    app.run("select.editSaved", json!({"name": "Ellipse", "delete": true})).unwrap();
    assert!(!enabled(&app, "select.recall2"));
    assert!(shown_state(&app, "select.recall2", &Value::Null).is_none());
    assert!(shown_state(&app, "select.recall1", &Value::Null).is_some());
}

#[test]
fn update_selection_follows_save_selection_and_needs_a_recall() {
    let mut app = app_with_a_rectangle();
    let entries = menu_entries(&app);
    let at = |id: &str| entries.iter().position(|e| e.command.as_deref() == Some(id));
    assert_eq!(at("select.update").map(|i| i - 1), at("select.save"));
    app.run("select.save", json!({"name": "Box"})).unwrap();
    assert!(!enabled(&app, "select.update"));
    app.run("shape.ellipse", json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap();
    app.run("select.recall1", json!({})).unwrap();
    assert!(enabled(&app, "select.update"));
    app.run("select.all", json!({})).unwrap();
    invoke(&mut app, "select.update", json!({}));
    app.run("select.none", json!({})).unwrap();
    assert_eq!(app.run("select.recall1", json!({})).unwrap()["count"], 2);
}

/// #8521: Type > Change Case while the Type tool has characters selected changes those
/// characters only; with a caret alone it changes the whole object, as with the object selected.
#[test]
fn change_case_from_the_menu_changes_the_characters_the_type_tool_selects() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 40, "y": 40, "text": "hello world"})).unwrap()["id"].as_u64().unwrap();
    let plain = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 6, "caret": 11}));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app), "hello WORLD");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 3, "caret": 3}));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app), "HELLO WORLD");
}

/// #8521: after Select All in a frame of threaded text, Type > Change Case changes every frame of
/// the story, not only the frame the Type tool edits.
#[test]
fn change_case_from_the_menu_after_select_all_changes_every_frame_of_a_threaded_story() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let story = "the quick brown fox jumps over the lazy dog and keeps running far beyond the first frame ".repeat(4);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    let plain = |app: &VectorcraftApp, id: u64| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    assert!(!plain(&app, b).trim().is_empty(), "the story runs on into the second frame");
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app, a) + &plain(&app, b), story.to_uppercase());
}

#[test]
fn select_same_link_block_series_selects_a_thread_from_the_menu() {
    let mut app = app_with_a_rectangle();
    let entry = menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some("select.same.linkBlockSeries")).expect("menu entry");
    assert_eq!((entry.path, entry.label.as_str()), (vec!["Select".to_string(), "Same".to_string()], "Link Block Series"));
    // A rectangle selected: no type, so the item is off.
    assert!(!enabled(&app, "select.same.linkBlockSeries"));
    let frame = |app: &mut VectorcraftApp, x: i32| {
        app.run("text.create", json!({"x": x, "y": 40, "text": "words ".repeat(40), "area": {"width": 60, "height": 30}})).unwrap()["id"].clone()
    };
    let (a, b) = (frame(&mut app, 0), frame(&mut app, 100));
    app.run("select.set", json!({"ids": [a.clone(), b.clone()]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    app.run("select.set", json!({"ids": [b.clone()]})).unwrap();
    assert!(enabled(&app, "select.same.linkBlockSeries"));
    invoke(&mut app, "select.same.linkBlockSeries", json!({}));
    let ids: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|i| i.0).collect();
    assert_eq!(json!(ids), json!([a, b]));
}

#[test]
fn select_same_text_fill_and_stroke_color_follows_text_stroke_color_in_the_menu() {
    let mut app = app_with_a_rectangle();
    let entries = menu_entries(&app);
    let at = |id: &str| entries.iter().position(|e| e.command.as_deref() == Some(id));
    let entry = at("select.same.textFillAndStrokeColor").map(|i| &entries[i]).expect("menu entry");
    assert_eq!((entry.path.clone(), entry.label.as_str()), (vec!["Select".to_string(), "Same".to_string()], "Text Fill & Stroke Color"));
    assert_eq!(at("select.same.textStrokeColor").map(|i| i + 1), at("select.same.textFillAndStrokeColor"));
    let text = |app: &mut VectorcraftApp, y: i32, fill: &str, stroke: &str| {
        let id = app.run("text.create", json!({"x": 0, "y": y, "text": "type"})).unwrap()["id"].clone();
        app.run("text.setRangeStyle", json!({"id": id.clone(), "start": 0, "end": 4, "fill": fill, "stroke": stroke})).unwrap();
        id
    };
    let a = text(&mut app, 40, "#ff0000", "#0000ff");
    let b = text(&mut app, 80, "#ff0000", "#0000ff");
    let _ = text(&mut app, 120, "#ff0000", "#00ff00");
    app.run("select.set", json!({"ids": [a.clone()]})).unwrap();
    invoke(&mut app, "select.same.textFillAndStrokeColor", json!({}));
    let ids: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|i| i.0).collect();
    assert_eq!(json!(ids), json!([a, b]));
}

#[test]
fn recent_fonts_and_corner_widget_toggle() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let (a, b) = ("Inter".to_string(), "JetBrains Mono".to_string());
    app.run("text.create", json!({"x": 10, "y": 10, "text": "Hi"})).unwrap();
    app.run("text.setStyle", json!({"font": a})).unwrap();
    app.run("text.setStyle", json!({"font": b})).unwrap();
    assert_eq!(app.ui.recent_fonts, vec![b.clone(), a.clone()]);
    assert_eq!(dynamic_label(&app, "type.recentFont2", "Recent Font"), a);
    assert!(enabled(&app, "type.recentFont2") && !enabled(&app, "type.recentFont3"));
    app.run("type.recentFont2", json!({})).unwrap();
    assert_eq!(app.ui.recent_fonts[0], a);
    assert_eq!(dynamic_label(&app, "view.cornerWidget", ""), "Hide Corner Widget");
    app.run("view.cornerWidget", json!({})).unwrap();
    assert_eq!(dynamic_label(&app, "view.cornerWidget", ""), "Show Corner Widget");
}

/// Hide Shape Widgets (`view.shapeWidgets`, the shape tools' Control bar button) flips its label and
/// the setting, `on` sets it, a non-boolean `on` is an error that leaves it, the setting is saved
/// with the interface state, and state saved before the setting existed loads with the widgets on.
#[test]
fn shape_widgets_command_toggles_and_takes_on() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(app.ui.view.shape_widgets, "on by default");
    assert_eq!(dynamic_label(&app, "view.shapeWidgets", ""), "Hide Shape Widgets");
    assert_eq!(app.run("view.shapeWidgets", json!({})).unwrap(), json!(false));
    assert_eq!(dynamic_label(&app, "view.shapeWidgets", ""), "Show Shape Widgets");
    assert!(!app.view_info().shape_widgets);
    assert_eq!(app.run("view.shapeWidgets", json!({"on": false})).unwrap(), json!(false));
    assert!(app.run("view.shapeWidgets", json!({"on": "yes"})).is_err());
    assert!(!app.ui.view.shape_widgets, "a bad `on` changes nothing");
    assert_eq!(app.run("view.shapeWidgets", json!({"on": true})).unwrap(), json!(true));
    assert!(app.view_info().shape_widgets);
    app.ui.view.shape_widgets = false;
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let loaded: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
    assert!(!loaded.view.shape_widgets, "the setting is saved");
    saved["view"].as_object_mut().unwrap().remove("shape_widgets");
    let older: crate::UiState = serde_json::from_value(saved).unwrap();
    assert!(older.view.shape_widgets, "older saved state shows the widgets");
    assert!(UI_COMMANDS.iter().any(|c| c.0 == "view.shapeWidgets" && c.2.is_empty()), "no default key");
}

/// View › Precise Cursors has no menu item or default key, but the command (assignable in Keyboard Shortcuts)
/// writes General › Use Precise Cursors, the value the dialog and the saved preferences read.
#[test]
fn precise_cursors_command_toggles_the_preference() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(!app.session.prefs.use_precise_cursors);
    assert_eq!(app.run("view.preciseCursors", json!({})).unwrap(), json!(true));
    assert!(app.session.prefs.use_precise_cursors);
    assert_eq!(app.ui.engine_prefs["usePreciseCursors"], json!(true), "saved with the UI state");
    assert!(UI_COMMANDS.iter().any(|c| c.0 == "view.preciseCursors" && c.2.is_empty()), "assignable, no default key");
    assert_eq!(app.run("view.preciseCursors", json!({})).unwrap(), json!(false));
    assert!(!app.session.prefs.use_precise_cursors);
}

/// The command is listed in Edit › Keyboard Shortcuts without a key and takes one the user types; with the
/// key it is the command that runs.
#[test]
fn precise_cursors_command_is_listed_and_assignable_in_the_shortcut_editor() {
    use crate::shortcut_editor as ed;
    const ID: &str = "view.preciseCursors";
    let e = ed::entry(ID).expect("listed in the editor");
    assert_eq!((e.label.as_str(), e.group.as_str(), e.is_tool), ("Use Precise Cursors", "View", false));
    assert_eq!(ed::default_of(ID), None, "no default key");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    // The `shortcuts.*` commands read the window's keymap, which its first frame builds.
    crate::tests::synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    let shortcut = |app: &mut VectorcraftApp| {
        let rows = app.run("shortcuts.list", json!({ "query": ID })).unwrap();
        rows.as_array().and_then(|rows| rows.iter().find(|r| r["id"] == ID)).expect("listed")["shortcut"].clone()
    };
    assert_eq!(shortcut(&mut app), Value::Null);
    app.run("shortcuts.set", json!({"id": ID, "shortcut": "Cmd+Alt+Shift+Q"})).unwrap();
    let typed = craft::keymap::Binding::parse("Cmd+Alt+Shift+Q").unwrap().trigger.to_string();
    assert_eq!(shortcut(&mut app), json!(typed), "assigned");
    // A key another command holds is refused, so the new command can't take it over silently.
    assert!(app.run("shortcuts.set", json!({"id": ID, "shortcut": "Cmd+Alt+Shift+P"})).is_err());
    assert_eq!(shortcut(&mut app), json!(typed), "the refused key changed nothing");
    app.run("shortcuts.set", json!({"id": ID, "shortcut": null})).unwrap();
    assert_eq!(shortcut(&mut app), Value::Null, "cleared again");
}

/// The command is a preference, not an edit: no undo step, no unsaved changes, with a document open.
#[test]
fn precise_cursors_command_is_not_an_edit() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let steps = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
    };
    let before = steps(&app);
    assert!(!before.2);
    app.run("view.preciseCursors", json!({})).unwrap();
    assert!(app.session.prefs.use_precise_cursors);
    assert_eq!(steps(&app), before);
}

/// A command of the grid's choices flips the preference that Preferences shows and saves, reports it as its checked
/// state, and edits no document. Given a parameter it is an error and changes nothing.
#[test]
fn grid_option_commands_flip_their_preference() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let document = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (st.history.undo.len(), st.is_dirty())
    };
    let before = document(&app);
    assert_eq!(checked(&app, "view.grid.dots", &json!({})), Some(false));
    assert_eq!(app.run("view.grid.dots", json!({})).unwrap(), json!(true));
    assert_eq!(app.session.prefs.grid_style, "dots");
    assert_eq!(app.ui.engine_prefs["gridStyle"], json!("dots"), "saved with the UI state");
    assert_eq!(checked(&app, "view.grid.dots", &json!({})), Some(true));
    assert_eq!(app.run("view.grid.dots", json!({})).unwrap(), json!(false));
    assert_eq!(app.session.prefs.grid_style, "lines");

    let nudges = app.session.prefs.snap_keyboard_nudges_to_grid;
    let refused = app.run("view.grid.snapNudges", json!({"on": true})).unwrap_err();
    assert!(refused.contains("view.grid.snapNudges"), "{refused}");
    assert_eq!(app.session.prefs.snap_keyboard_nudges_to_grid, nudges);
    assert_eq!(app.run("view.grid.snapNudges", Value::Null).unwrap(), json!(!nudges));
    assert_eq!(app.session.prefs.snap_keyboard_nudges_to_grid, !nudges);
    assert_eq!(document(&app), before);
}

/// The Selection Options commands choose the selection box's rule or turn a switch the other way, return the new value
/// and are checked by it. They make no undo step, refuse parameters, and leave the rule in use as it is.
#[test]
fn selection_options_commands_set_the_preferences() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let none = json!({});
    for (id, value) in [("boxEnclosed", "enclosed"), ("boxDirectional", "directional"), ("boxTouching", "touching")] {
        let id = format!("selectionOptions.{id}");
        assert_eq!(checked(&app, &id, &none), Some(false), "{id}");
        assert_eq!(app.run(&id, json!({})).unwrap(), json!(value), "{id}");
        assert_eq!(checked(&app, &id, &none), Some(true), "{id}");
        assert_eq!(app.run(&id, json!({})).unwrap(), json!(value), "{id} again keeps the rule");
        assert_eq!(app.session.prefs.marquee_selection, value);
    }
    let click = "selectionOptions.objectByPathOnly";
    assert_eq!(app.run(click, json!({})).unwrap(), json!(true));
    assert_eq!(checked(&app, click, &none), Some(true));
    assert_eq!(app.run(click, json!({})).unwrap(), json!(false), "a second run turns it off");
    assert_eq!(checked(&app, click, &none), Some(false));
    for id in ["selectionOptions.boxEnclosed", click] {
        assert!(app.run(id, json!({"on": true})).is_err(), "{id} takes no parameters");
    }
    assert_eq!(app.session.prefs.marquee_selection, "touching", "a refused command changes nothing");
    assert!(!app.session.prefs.object_selection_by_path_only);
    let st = app.session.active().unwrap();
    assert!(st.history.undo.is_empty() && !st.is_dirty(), "a preference is no edit of the document");
}

/// Settings that hold a selection box rule this version does not have show Touching, the rule the tool then follows,
/// and choosing Touching saves it.
#[test]
fn an_unknown_selection_box_rule_shows_as_touching() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.prefs.marquee_selection = "lasso".into();
    let none = json!({});
    assert_eq!(checked(&app, "selectionOptions.boxTouching", &none), Some(true));
    assert_eq!(checked(&app, "selectionOptions.boxEnclosed", &none), Some(false));
    assert_eq!(checked(&app, "selectionOptions.boxDirectional", &none), Some(false));
    app.run("selectionOptions.boxTouching", json!({})).unwrap();
    assert_eq!(app.session.prefs.marquee_selection, "touching");
}

/// Edit › Keyboard Shortcuts lists the Selection Options commands under Window › Control, with no key of their own.
#[test]
fn selection_options_commands_take_a_shortcut() {
    use crate::shortcut_editor as ed;
    const ID: &str = "selectionOptions.boxEnclosed";
    let entry = ed::entry(ID).expect("listed in the editor");
    assert_eq!((entry.label.as_str(), entry.group.as_str()), ("Selection Box: Fully Enclosed", "Window › Control"));
    assert_eq!(ed::default_of(ID), None, "no default key");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    crate::tests::synthetic::key_frame(&mut app, &crate::testing::ui_context(), vec![]);
    app.run("shortcuts.set", json!({"id": ID, "shortcut": "Cmd+Alt+Shift+Q"})).unwrap();
    let rows = app.run("shortcuts.list", json!({ "query": ID })).unwrap();
    let row = rows.as_array().and_then(|rows| rows.iter().find(|row| row["id"] == ID)).expect("listed");
    let typed = craft::keymap::Binding::parse("Cmd+Alt+Shift+Q").unwrap().trigger.to_string();
    assert_eq!(row["shortcut"], json!(typed));
}

/// A New Type Options command turns its preference the other way, returns the new value and is checked by it. It makes no
/// undo step and refuses parameters, which change nothing.
#[test]
fn new_type_options_commands_turn_the_preferences() {
    const ID: &str = "newTypeOptions.autoSizeAreaType";
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    for on in [true, false] {
        assert_eq!(app.run(ID, json!({})).unwrap(), json!(on));
        assert_eq!(app.session.prefs.auto_size_area_type, on);
        assert_eq!(app.ui.engine_prefs["autoSizeAreaType"], json!(on), "saved with the UI state");
        assert_eq!(checked(&app, ID, &json!({})), Some(on));
    }
    for params in [json!({"on": true}), json!([true])] {
        assert!(app.run(ID, params.clone()).is_err(), "{params}");
    }
    assert!(!app.session.prefs.auto_size_area_type, "a refused command changes nothing");
    let st = app.session.active().unwrap();
    assert!(st.history.undo.is_empty() && !st.is_dirty(), "a preference is no edit of the document");
}

/// Edit › Keyboard Shortcuts lists the New Type Options commands under Window › Control, with no key of their own.
#[test]
fn new_type_options_commands_are_listed_for_a_shortcut() {
    use crate::shortcut_editor as ed;
    const ID: &str = "newTypeOptions.typedLists";
    let entry = ed::entry(ID).expect("listed in the editor");
    assert_eq!((entry.label.as_str(), entry.group.as_str()), ("Start Lists From Typed Markers", "Window › Control"));
    assert_eq!(ed::default_of(ID), None, "no default key");
}

/// Selection & Anchor Display › Zoom to Selection (#394): Zoom In and Zoom Out bring the
/// selection to the middle; off, they keep the view's centre.
#[test]
fn zoom_to_selection_centres_the_selection() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 40, "height": 20})).unwrap();
    let center = |app: &VectorcraftApp| app.view().unwrap().center;
    let start = center(&app);
    app.run("prefs.set", json!({"key": "zoomToSelection", "value": false})).unwrap();
    app.run("view.zoomIn", json!({})).unwrap();
    assert_eq!(center(&app), start, "off: the view's centre stays");
    app.run("prefs.set", json!({"key": "zoomToSelection", "value": true})).unwrap();
    app.run("view.zoomOut", json!({})).unwrap();
    assert_eq!(center(&app), craft_geom::Point::new(30.0, 30.0), "on: the selection's centre");
}

#[test]
fn recent_files_track_opens_and_saves() {
    let dir = std::env::temp_dir().join(format!("dc-recent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = VectorcraftApp::new(
        vectorcraft_engine::Session::new(),
        crate::Services {
            read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
            write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))),
            ..Default::default()
        },
    );
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let (a, b) = (dir.join("a.vectorcraft"), dir.join("b.vectorcraft"));
    for p in [&a, &b, &a] {
        app.run("file.saveAs", json!({"path": p.to_string_lossy()})).unwrap();
    }
    assert_eq!(app.ui.recent_files, [a.to_string_lossy(), b.to_string_lossy()]);
    assert_eq!(dynamic_label(&app, "file.openRecent2", ""), "b.vectorcraft");
    assert!(enabled(&app, "file.openRecent2") && !enabled(&app, "file.openRecent3"));
    app.run("file.openRecent2", json!({})).unwrap();
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.ui.recent_files[0], b.to_string_lossy(), "reopening moves it to the top");
    app.run("file.clearRecent", json!({})).unwrap();
    assert!(app.ui.recent_files.is_empty() && app.run("file.openRecent1", json!({})).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

/// #11179: Object › Plug-ins has no Enclosing Lasso or Polygonal Lasso submenu, and no menu item
/// selects either tool. Both tools stay in the Lasso tool's group, in the command palette and
/// selectable with `tool.select`. Smart Pen keeps its submenu.
#[test]
fn plugins_menu_has_no_lasso_tool_submenus() {
    fn selects(nodes: &[Node], tool: &str) -> bool {
        nodes.iter().any(|n| match n {
            Node::Item(it) => it.command.id == "tool.select" && it.command.params["tool"] == tool,
            Node::Submenu { children, .. } => selects(children, tool),
            _ => false,
        })
    }
    let object = menu_nodes("Object");
    let plugins = submenu_nodes(&object, "Plug-ins").expect("Object › Plug-ins is in the bar");
    for label in ["Enclosing Lasso", "Polygonal Lasso"] {
        assert!(submenu_nodes(plugins, label).is_none(), "{label} has no submenu");
    }
    assert!(submenu_nodes(plugins, "Smart Pen").is_some(), "Smart Pen keeps its submenu");

    let all: Vec<Node> = menu_tree().into_iter().flat_map(|(_, children)| children).collect();
    let palette = crate::palette::items();
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    for id in [vectorcraft_tools::addons::enclosing_lasso::ID, vectorcraft_tools::addons::polygonal_lasso::ID] {
        assert!(!selects(&all, id), "no menu item selects {id}");
        assert_eq!(vectorcraft_tools::catalog::group_of(id), vectorcraft_tools::catalog::group_of("lasso"), "{id} is in the Lasso group");
        assert!(palette.iter().any(|(_, p)| *p == format!("tool:{id}")), "the palette lists {id}");
        app.run("tool.select", json!({"tool": id})).unwrap();
        assert_eq!(app.session.tool_id(), id);
    }
}

/// #543: Object › Image Trace › Make and Make and Expand trace with the Default preset at once,
/// with no form asking for a preset's name.
#[test]
fn image_trace_make_traces_with_the_default_preset() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    for cmd in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        let e = menu_entries(&app).into_iter().find(|e| e.command.as_deref() == Some(cmd)).unwrap();
        assert_eq!(e.path, ["Object", "Image Trace"]);
        assert_eq!(click_target(&e.label, cmd, &e.params), (cmd.to_string(), json!({"preset": "Default"})), "{}", e.label);
    }
}

#[test]
fn expand_appearance_is_an_object_menu_item_only() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let paths: Vec<Vec<String>> =
        menu_entries(&app).into_iter().filter(|e| e.command.as_deref() == Some("effect.expandAppearance")).map(|e| e.path).collect();
    assert_eq!(paths, [vec!["Object".to_string()]]);
}

/// Object › Blend › Make… opens Blend Options first, so its menu item and its command (the Command palette and
/// Keyboard Shortcuts row) end with "…" and Insert Menu Item does not list it as an action step. Blend Options…
/// stays: Make needs two or more selected objects and always makes a blend, while Blend Options… edits the selected
/// blends' options or, with no blend selected, the options new blends start with, without making a blend.
#[test]
fn blend_make_is_labeled_as_opening_a_dialog_and_blend_options_stays() {
    let object = menu_nodes("Object");
    let blend = submenu_nodes(&object, "Blend").expect("Object › Blend");
    assert_eq!(ids_labelled(blend, "Make…"), ["object.blend.make"]);
    assert_eq!(vectorcraft_engine::find_command("object.blend.make").map(|c| c.label), Some("Make…"), "the command label matches the menu item");
    let palette = crate::palette::items();
    let in_palette = palette.iter().any(|(label, id)| (label.as_str(), id.as_str()) == ("Object › Blend › Make…", "object.blend.make"));
    assert!(in_palette, "in the command palette");
    let steps = crate::menus::insertable_items(true, &crate::menus::Listed::default());
    assert!(!steps.iter().any(|item| item.command == "object.blend.make"), "an item that asks for values first is not an action step");
    assert!(steps.iter().any(|item| item.command == "object.blend.release"), "its submenu's other items still are");
    assert_eq!(ids_labelled(blend, "Blend Options…"), ["object.blend.options"]);
}

/// Object › Distribute follows Object › Align and lists the Align panel's Distribute Objects and
/// Distribute Spacing buttons, each item running the button's command: dimmed with nothing
/// selected, spacing three objects evenly, and with a key object sending the Distribute Spacing value.
#[test]
fn object_distribute_runs_the_distribute_buttons() {
    let object = menu_nodes("Object");
    let subs: Vec<&str> = object.iter().filter_map(|n| if let Node::Submenu { label, .. } = n { Some(label.as_str()) } else { None }).collect();
    let align = subs.iter().position(|l| *l == "Align").unwrap_or_else(|| panic!("Object › Align: {subs:?}"));
    assert_eq!(subs.get(align + 1), Some(&"Distribute"), "{subs:?}");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let items = |app: &VectorcraftApp| -> Vec<MenuEntry> { menu_entries(app).into_iter().filter(|e| e.path == ["Object", "Distribute"]).collect() };
    let listed: Vec<(String, Option<String>)> = items(&app).into_iter().map(|e| (e.label, e.command)).collect();
    let expected: Vec<(String, Option<String>)> = [
        ("Horizontal Distribute Left", "align.distributeHorizontalLeft"),
        ("Horizontal Distribute Center", "align.distributeHorizontalCenter"),
        ("Horizontal Distribute Right", "align.distributeHorizontalRight"),
        ("Vertical Distribute Top", "align.distributeVerticalTop"),
        ("Vertical Distribute Center", "align.distributeVerticalCenter"),
        ("Vertical Distribute Bottom", "align.distributeVerticalBottom"),
        ("Horizontal Distribute Space", "align.distributeHorizontalSpace"),
        ("Vertical Distribute Space", "align.distributeVerticalSpace"),
    ]
    .into_iter()
    .map(|(l, id)| (l.to_string(), Some(id.to_string())))
    .collect();
    assert_eq!(listed, expected);
    assert!(items(&app).iter().all(|e| !e.enabled), "nothing selected");
    let ids: Vec<Value> = [0, 30, 100]
        .into_iter()
        .map(|x| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 10, "height": 10})).unwrap()["id"].clone())
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    let lefts = |app: &VectorcraftApp| -> Vec<f64> {
        let doc = &app.session.active().unwrap().doc;
        ids.iter().map(|id| doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap().x0).collect()
    };
    let click = |app: &mut VectorcraftApp, label: &str| {
        let e = items(app).into_iter().find(|e| e.label == label).unwrap_or_else(|| panic!("{label}"));
        assert!(e.enabled, "{label}");
        let (id, p) = click_target(&e.label, e.command.as_deref().unwrap_or_default(), &e.params);
        invoke(app, &id, p);
    };
    click(&mut app, "Horizontal Distribute Left");
    assert_eq!(lefts(&app), [0.0, 50.0, 100.0], "{}", app.ui.status);
    app.ui.align_spacing = 5.0;
    app.run("select.key", json!({"id": ids[0]})).unwrap();
    click(&mut app, "Horizontal Distribute Space");
    assert_eq!(lefts(&app), [0.0, 15.0, 30.0], "{}", app.ui.status);
}

/// Isolation keeps the Lock and Hide actions available for selected members.
#[test]
fn lock_and_hide_menus_are_enabled_in_isolation_mode() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let a = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", json!({"x": 80, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    app.run("select.none", json!({})).unwrap();
    let lock_unselected = |app: &VectorcraftApp| crate::menus::enabled(app, "object.lock.unselected");
    assert!(!lock_unselected(&app), "nothing selected");
    app.run("select.set", json!({"ids": [a, b.clone()]})).unwrap();
    assert!(lock_unselected(&app), "selection present");
    let g = app.run("object.group", json!({})).unwrap()["id"].clone();
    let lock_and_hide: Vec<String> = menu_entries(&app)
        .into_iter()
        .filter(|e| {
            let path: Vec<&str> = e.path.iter().map(String::as_str).collect();
            matches!(path[..], ["Object", "Lock" | "Hide"]) || path == ["Object"] && matches!(e.label.as_str(), "Unlock All" | "Show All")
        })
        .filter_map(|e| e.command)
        .collect();
    assert_eq!(
        lock_and_hide,
        [
            "object.lock",
            "object.lock.above",
            "object.lock.otherLayers",
            "object.unlockAll",
            "object.hide",
            "object.hide.above",
            "object.hide.otherLayers",
            "object.hide.unselected",
            "object.showAll"
        ]
    );
    let shown = |app: &VectorcraftApp| -> Vec<bool> {
        let entries = menu_entries(app);
        lock_and_hide
            .iter()
            .chain([&"object.group".to_string()])
            .map(|id| entries.iter().any(|e| e.command.as_ref() == Some(id) && e.enabled))
            .collect()
    };
    app.run("object.isolate", json!({"id": g.clone()})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    assert_eq!(shown(&app), [true; 10], "in isolation mode");
    assert!(lock_unselected(&app), "shortcut command remains enabled in isolation");
    assert!(crate::menus::enabled(&app, "object.hide.unselected"), "Hide Unselected remains enabled in isolation");
    let chord = crate::shortcut_editor::default_of("object.hide.unselected").expect("default Hide Unselected shortcut");
    assert_eq!(craft::menu::Chord::parse(chord).unwrap(), craft::menu::Chord::parse("Cmd+Alt+Shift+3").unwrap());
    app.run("object.exitIsolation", json!({})).unwrap();
    app.run("select.set", json!({"ids": [g]})).unwrap();
    assert_eq!(shown(&app), [true; 10], "after Exit Isolation Mode");
}

/// Object › Unlock All and Object › Show All clicked with Shift+Alt held run with
/// `scope: "group"`; clicked without them, or with only one of the two, they run on the whole
/// document as before. The swap itself is the framework's; this is the model's table of it.
#[test]
fn unlock_all_and_show_all_clicked_with_shift_alt_act_within_the_group() {
    let object = menu_nodes("Object");
    let held = |chord: &str| craft::menu::Chord::parse(chord).unwrap().mods;
    for id in ["object.unlockAll", "object.showAll"] {
        let item = object
            .iter()
            .find_map(|n| match n {
                Node::Item(it) if it.command.id == id => Some(it),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{id} is not in the Object menu"));
        let alternate = item.alternate.as_ref().unwrap_or_else(|| panic!("{id} has no alternate"));
        assert!(alternate.selected_by(held("Shift+Alt+A")), "{id} with Shift+Alt");
        assert_eq!((alternate.command.id.as_str(), &alternate.command.params), (id, &json!({"scope": "group"})), "{id} with Shift+Alt");
        for chord in ["A", "Shift+A", "Alt+A"] {
            assert!(!alternate.selected_by(held(chord)), "{id} with {chord}");
        }
        assert!(item.command.params.get("scope").is_none(), "{id} acts on the whole document");
    }
}

/// #4116: Window › New Window is enabled with a document open and opens a second view of it; with
/// no document open it is greyed out.
#[test]
fn new_window_opens_a_view_of_the_current_document() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(!enabled(&app, "window.newWindow"), "no document to open a window on");
    assert_eq!(app.run("window.newWindow", json!({})).unwrap_err(), "no document open");
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert!(enabled(&app, "window.newWindow"));
    assert_eq!(app.run("window.newWindow", json!({})).unwrap(), json!({"index": 0, "view": 2}));
    assert_eq!(app.session.documents().len(), 1, "the same document, in a second window");
}

/// #4143: Window menu panels and panel submenus are listed in alphabetical order according to the
/// active interface language (e.g. French), rather than staying frozen in English alphabetical order.
#[test]
fn window_menu_panels_are_sorted_alphabetically_in_active_language() {
    use crate::i18n::{Lang, current, name_sort_key, set_current, tr, tr_id};

    let prev = current();

    // 1. In English: panels between separator 2 and 3 are alphabetical.
    set_current(Lang::EN);
    let window = menu_nodes("Window");

    let seps = separators(&window);
    assert!(seps.len() >= 3, "Window menu should have at least 3 separators");
    let panels = &window[seps[1] + 1..seps[2]];

    let item_display = |it: &Node, lang: Lang| -> String {
        match it {
            Node::Item(item) => tr_id(lang, &item.command.id, &item.label).to_string(),
            Node::Submenu { label, .. } | Node::Heading(label) => tr(lang, label).to_string(),
            _ => String::new(),
        }
    };

    let en_keys: Vec<String> = panels.iter().map(|it| name_sort_key(&item_display(it, Lang::EN))).collect();
    assert!(en_keys.windows(2).all(|w| w[0] <= w[1]), "English panels must be alphabetical: {en_keys:?}");

    // 2. In French: panels are sorted alphabetically by their French names.
    let fr = Lang::from_code("fr").unwrap();
    set_current(fr);
    let window_fr = menu_nodes("Window");
    let seps_fr = separators(&window_fr);
    let panels_fr = &window_fr[seps_fr[1] + 1..seps_fr[2]];

    let fr_labels: Vec<String> = panels_fr.iter().map(|it| item_display(it, fr)).collect();
    let fr_keys: Vec<String> = fr_labels.iter().map(|l| name_sort_key(l)).collect();
    assert!(fr_keys.windows(2).all(|w| w[0] <= w[1]), "French panels must be alphabetical: {fr_labels:?}");

    // Specific French placements:
    // Calques (Layers) is under C, Plans de travail (Artboards) is under P, Nuancier (Swatches) is under N.
    let pos = |name: &str| fr_labels.iter().position(|l| l == name).unwrap_or_else(|| panic!("missing {name} in {fr_labels:?}"));
    assert!(pos("Aspect") < pos("Calques"), "Aspect before Calques");
    assert!(pos("Calques") < pos("Dégradé"), "Calques before Dégradé");
    assert!(pos("Nuancier") < pos("Plans de travail"), "Nuancier before Plans de travail");
    assert!(pos("Plans de travail") < pos("Texte"), "Plans de travail before Texte");

    // 3. Type submenu is also alphabetical in French.
    let type_sub = panels_fr
        .iter()
        .find_map(|it| match it {
            Node::Submenu { label, children, .. } if label == "Type" => Some(children),
            _ => None,
        })
        .unwrap();
    let type_labels: Vec<String> = type_sub.iter().map(|it| item_display(it, fr)).collect();
    let type_keys: Vec<String> = type_labels.iter().map(|l| name_sort_key(l)).collect();
    assert!(type_keys.windows(2).all(|w| w[0] <= w[1]), "Type submenu must be alphabetical: {type_labels:?}");
    assert_eq!(type_labels, vec!["Caractère", "Glyphes", "OpenType", "Paragraphe", "Styles de caractère", "Styles de paragraphe", "Tabulations",]);

    // 4. In Polish: Łącza (Links) folds to L and sorts before Warstwy and Zmienne.
    let pl = Lang::from_code("pl").unwrap();
    set_current(pl);
    let window_pl = menu_nodes("Window");
    let seps_pl = separators(&window_pl);
    let panels_pl = &window_pl[seps_pl[1] + 1..seps_pl[2]];
    let pl_labels: Vec<String> = panels_pl.iter().map(|it| item_display(it, pl)).collect();
    let pl_keys: Vec<String> = pl_labels.iter().map(|l| name_sort_key(l)).collect();
    assert!(pl_keys.windows(2).all(|w| w[0] <= w[1]), "Polish panels must be alphabetical: {pl_labels:?}");
    let pos_pl = |name: &str| pl_labels.iter().position(|l| l == name).unwrap_or_else(|| panic!("missing {name} in {pl_labels:?}"));
    assert!(pos_pl("Łącza") < pos_pl("Warstwy"), "Łącza before Warstwy");
    assert!(pos_pl("Warstwy") < pos_pl("Zmienne"), "Warstwy before Zmienne");

    set_current(prev);
}

#[test]
fn selection_tools_toggle_can_keep_the_drawing_tool_for_one_modifier_hold() {
    for os in [egui::os::OperatingSystem::Windows, egui::os::OperatingSystem::Mac] {
        check_selection_tools_toggle_during_hold(os);
    }
}

fn check_selection_tools_toggle_during_hold(os: egui::os::OperatingSystem) {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

    let mut app = app_with_a_rectangle();
    let ctx = crate::testing::ui_context();
    ctx.set_os(os);
    let mac_cmd = os == egui::os::OperatingSystem::Mac;
    let hold = egui::Modifiers { ctrl: !mac_cmd, mac_cmd, command: true, ..Default::default() };
    let cmd = Mods { cmd: true, ..Default::default() };
    let frame = |app: &mut VectorcraftApp, modifiers, mut events: Vec<egui::Event>| {
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        crate::testing::app_frame(app, &ctx, egui::RawInput { events, ..Default::default() });
    };
    let toggle = |app: &mut VectorcraftApp| app.run("tool.switchSelectionTools", json!({})).unwrap();

    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    app.run("tool.select", json!({"tool": "rectangle"})).unwrap();
    frame(&mut app, hold, vec![]);
    assert_eq!(toggle(&mut app), json!({"tool": "selection"}), "a saved preference missing the key keeps the ordinary permanent switch");
    app.run("tool.select", json!({"tool": "rectangle"})).unwrap();
    app.run("prefs.set", json!({"key": "keepDrawingToolDuringSelectionHold", "value": true})).unwrap();

    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"));
    let before = app.session.active().unwrap().history.undo.len();
    assert_eq!(toggle(&mut app), json!({"tool": "rectangle"}));
    assert_eq!(app.session.lent_tool_id(&cmd), Some("directSelection"));
    let view = app.view_info();
    let pointer = |kind| PointerEvent { mods: cmd, ..PointerEvent::new(kind, 20.0, 20.0) };
    app.session.pointer(&pointer(PointerKind::Down), view).unwrap();
    assert_eq!(app.session.tool_id(), "directSelection");
    let _ = toggle(&mut app);
    assert_eq!(app.session.tool_id(), "directSelection", "the held pointer keeps its tool");
    app.session.pointer(&pointer(PointerKind::Up), view).unwrap();
    assert_eq!(app.session.tool_id(), "rectangle");
    assert_eq!(app.session.lent_tool_id(&cmd), Some("directSelection"), "a pointer release is still the same modifier hold");

    frame(&mut app, egui::Modifiers::NONE, vec![]);
    frame(&mut app, hold, vec![]);
    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"), "a new hold has the usual borrowed tool");
    assert_eq!(toggle(&mut app), json!({"tool": "rectangle"}));
    frame(&mut app, hold, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::ModifiersChanged(hold)]);
    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"), "a release and re-press in one frame start a fresh hold");
    assert_eq!(toggle(&mut app), json!({"tool": "rectangle"}));
    crate::testing::app_frame(
        &mut app,
        &ctx,
        egui::RawInput { focused: false, events: vec![egui::Event::WindowFocused(false)], ..Default::default() },
    );
    frame(&mut app, hold, vec![]);
    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"), "focus loss clears a choice whose release may be missed");
    frame(&mut app, egui::Modifiers::NONE, vec![]);
    assert_eq!(toggle(&mut app), json!({"tool": "selection"}), "{os:?}: the command still switches tools when the key is up");
    frame(&mut app, hold, vec![]);
    assert_eq!(toggle(&mut app), json!({"tool": "directSelection"}), "{os:?}: explicit Selection still switches permanently");
    assert_eq!(app.session.active().unwrap().history.undo.len(), before, "switching tools leaves artwork history intact");

    let shortcut = if mac_cmd { "Cmd+Shift+F7" } else { "Ctrl+Shift+F7" };
    app.run("shortcuts.set", json!({"id": "tool.switchSelectionTools", "shortcut": shortcut})).unwrap();
    app.run("tool.select", json!({"tool": "pen"})).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 50.0, 50.0), view).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 50.0, 50.0), view).unwrap();
    assert!(app.session.tool_ends_on_escape(view), "there is an unfinished Pen path to protect");
    let shift_hold = egui::Modifiers { shift: true, ..hold };
    let key = |pressed| egui::Event::Key { key: egui::Key::F7, physical_key: Some(egui::Key::F7), pressed, repeat: false, modifiers: shift_hold };
    frame(&mut app, shift_hold, vec![egui::Event::ModifiersChanged(shift_hold), key(true)]);
    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"), "{os:?}: the assigned shortcut switches the loan between Pen clicks");
    frame(&mut app, egui::Modifiers::NONE, vec![key(false), egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    frame(
        &mut app,
        hold,
        vec![
            egui::Event::ModifiersChanged(shift_hold),
            key(true),
            key(false),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            egui::Event::ModifiersChanged(hold),
        ],
    );
    assert_eq!(app.session.tool_id(), "pen", "a key dispatched after the modifier release cannot make a permanent switch");
    assert_eq!(app.session.lent_tool_id(&cmd), Some("directSelection"), "the expired shortcut cannot alter the new hold");
    assert!(app.session.tool_ends_on_escape(view), "the same Pen path remains open");

    app.run("tool.select", json!({"tool": "groupSelection"})).unwrap();
    app.run("tool.select", json!({"tool": "rectangle"})).unwrap();
    assert_eq!(app.session.lent_tool_id(&cmd), Some("groupSelection"));
    assert_eq!(toggle(&mut app), json!({"tool": "rectangle"}));
    assert_eq!(app.session.lent_tool_id(&cmd), Some("selection"), "Group Selection has the same switch direction as an explicit choice");
    frame(&mut app, egui::Modifiers::NONE, vec![]);
    frame(&mut app, hold, vec![]);
    assert_eq!(app.session.lent_tool_id(&cmd), Some("groupSelection"), "the new hold again borrows the user's normal choice");
}

#[test]
fn join_menu_follows_the_paths_the_action_can_join() {
    let mut app = app_with_a_rectangle();
    let context_has_join = |app: &VectorcraftApp| context_entries(app).iter().any(|entry| entry.command.as_deref() == Some("path.join"));
    assert!(!enabled(&app, "path.join"), "Object › Path dims Join for a closed shape");
    assert!(!context_has_join(&app), "the canvas menu omits Join for a closed shape");
    let rectangle = app.session.active().unwrap().selection.objects[0];
    let line = app.run("path.create", json!({"d": "M100 20 L160 45 L120 90"})).unwrap();
    assert!(enabled(&app, "path.join"));
    assert!(context_has_join(&app));

    app.run("select.set", json!({"ids": [rectangle.0, line["id"]]})).unwrap();
    app.run("object.compoundPath.make", json!({})).unwrap();
    assert!(enabled(&app, "path.join"), "the compound has an open member path");
    assert!(context_has_join(&app), "the canvas also offers Join on the compound");
    invoke(&mut app, "path.join", json!({}));
    assert!(!enabled(&app, "path.join"), "the open member path is now closed");
    assert!(!context_has_join(&app));
}

/// #8363: while Trim View is on, View › Guides › Show/Hide Guides and View › Show/Hide Grid are
/// greyed out (in the menu bar, on their keys and in the canvas context menu, where they stay
/// listed), refuse to run and leave the choices they keep alone; turning it off brings them back.
#[test]
fn trim_view_greys_out_show_guides_and_show_grid() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.grid = true;
    let listed = |app: &VectorcraftApp, id: &str| {
        fn find(nodes: &[Node], id: &str) -> bool {
            nodes.iter().any(|n| match n {
                Node::Item(it) => it.command.id == id,
                Node::Submenu { children, .. } => find(children, id),
                _ => false,
            })
        }
        find(&context_items(app), id)
    };
    for id in ["view.guides", "view.grid"] {
        assert!(enabled(&app, id), "{id} runs with Trim View off");
        assert!(listed(&app, id), "{id} is in the canvas context menu");
    }

    app.run("view.trimView", json!({})).unwrap();
    for id in ["view.guides", "view.grid"] {
        assert!(!enabled(&app, id), "{id} is greyed out while Trim View is on");
        assert!(listed(&app, id), "{id} stays in the canvas context menu, greyed out");
        assert!(app.run(id, json!({})).is_err(), "{id} does not run while Trim View is on");
    }
    assert!(app.ui.view.guides && app.ui.view.grid, "the choices stay as they were");
    assert_eq!(
        (dynamic_label(&app, "view.grid", "Show Grid").as_str(), dynamic_label(&app, "view.guides", "Show Guides").as_str()),
        ("Hide Grid", "Hide Guides")
    );

    app.run("view.trimView", json!({})).unwrap();
    for id in ["view.guides", "view.grid"] {
        assert!(enabled(&app, id), "{id} runs again with Trim View off");
    }
    app.run("view.guides", json!({})).unwrap();
    assert!(!app.ui.view.guides);
}
