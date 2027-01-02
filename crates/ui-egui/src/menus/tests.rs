use craft::menu::Node;

use super::*;
use crate::i18n::LangExt;
use craft::keymap::CommandRef;
use serde_json::Value;

include!("../tests/support/menus/tests.rs");

/// A UI command refuses an optional text or list of names of another type, and runs with a null as it does
/// without the param.
#[test]
fn ui_commands_refuse_an_optional_text_of_another_type() {
    use super::run::{UI_NAME_LIST_PARAMS, UI_TEXT_PARAMS, run_ui_command};
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    let cases = [
        (UI_TEXT_PARAMS, &[("ui.brushOptions", "name"), ("tool.select", "tool")][..], [json!(5), json!(["A"])]),
        (UI_NAME_LIST_PARAMS, &[("ui.saveBrushLibrary", "names")][..], [json!("A"), json!(["A", 5])]),
    ];
    for (rows, required, wrong) in cases {
        for &(id, key) in rows.iter().chain(required) {
            for value in &wrong {
                let error = run_ui_command(&mut app, id, &json!({key: value})).and_then(Result::err).unwrap_or_else(|| panic!("{id} {key}: {value}"));
                assert!(error.contains(&format!("`{key}` must be")), "{id} {value}: {error}");
            }
        }
    }
    assert!(!app.any_dialog_open(), "no dialog opened");
    app.run("ui.printPresetsDialog", json!({"selected": null})).unwrap();
    assert!(app.any_dialog_open(), "the manager opened");
}

/// A command of a panel, a dialog or a window refuses an optional param of another type: no dialog opens, no window
/// floats, and the document and the panels stay as they are. A null is a param left out, but Import and Export
/// Workspace refuse a null path.
#[test]
fn panel_and_dialog_commands_refuse_a_param_of_another_type() {
    use super::run::run_ui_command;
    const AT: &str = "`at` must be [x, y] numbers";
    const COLORS: &str = "`colors` must be a count of at least 1 or a list of colors";
    const INDEX: &str = "`index` must be a whole number of 0 or more";
    const NAME: &str = "`name` must be a string";
    const STROKE: &str = "`stroke` must be true or false";
    const VIEW: &str = "`view` needs the `index` of its document";
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let panels = (app.ui.color_guide_limit.clone(), st.layers_open.generation());
        (st.history.undo.len(), app.any_dialog_open(), app.ui.floating.len(), crate::workspaces::names(&app.ui), panels)
    };
    let before = state(&app);
    let ids = format!("`ids` must be an array of object ids, not [{id},\"a\"]");
    for (command, params, refused) in [
        ("window.arrange.floatInWindow", json!({"at": "10,10"}), AT),
        ("window.arrange.floatInWindow", json!({"at": [10, null]}), AT),
        ("window.arrange.floatInWindow", json!({"at": [1e300, 0]}), "`at` is out of range"),
        ("window.arrange.floatInWindow", json!({"view": "1"}), VIEW),
        ("window.arrange.floatInWindow", json!({"index": null, "view": 1}), VIEW),
        ("window.arrange.consolidateAllWindows", json!({"view": 1}), VIEW),
        ("window.workspace", json!({"name": 5}), NAME),
        ("window.workspace.new", json!({"name": 5}), NAME),
        ("window.workspace.delete", json!({"name": 5}), NAME),
        ("window.workspace.rename", json!({"name": 5, "to": "A"}), NAME),
        ("window.workspace.rename", json!({"name": "Essentials", "to": ["A"]}), "`to` must be a string"),
        ("window.workspace.export", json!({"name": 5, "path": "no-such-folder/a.vcworkspace"}), NAME),
        ("window.workspace.import", json!({"path": null}), "`path` must be a string"),
        ("window.workspace.export", json!({"path": null}), "`path` must be a string"),
        ("print.printerOptions", json!({"printer": 3}), "`printer` must be a string"),
        ("attributes.openUrl", json!({"url": ["https://example.com"]}), "`url` must be a string"),
        ("ui.colorGuideLimit", json!({"library": 5}), "`library` must be a string"),
        ("docInfo.save", json!({"selectionOnly": "yes"}), "`selectionOnly` must be true or false"),
        ("docInfo.save", json!({"category": 2}), "`category` must be a string"),
        ("ui.recolorDialog", json!({"colors": "3"}), COLORS),
        ("ui.recolorDialog", json!({"colors": 0}), COLORS),
        ("ui.recolorDialog", json!({"colors": ["#ff0000", 5]}), "bad color 5"),
        ("ui.recolorDialog", json!({"colors": ["#ff0000"], "group": "Reds"}), crate::dialogs::recolor::LIST_WITH_GROUP),
        ("ui.recolorDialog", json!({"colors": [], "group": "Reds"}), crate::dialogs::recolor::LIST_WITH_GROUP),
        ("ui.colorPicker", json!({"stroke": "yes"}), STROKE),
        ("ui.colorPicker", json!({"stroke": 1, "color": "#ff0000"}), STROKE),
        ("ui.shortcutImportDialog", json!({"dataBase64": "", "name": 5}), NAME),
        ("ui.svgFilterDialog", json!({"index": "0"}), INDEX),
        ("effect.dialog", json!({"effect": "convertToShape.ellipse", "index": -1}), INDEX),
        ("ui.widthPointEdit", json!({"id": id, "index": 0, "adjustAdjoining": 1}), "`adjustAdjoining` must be true or false"),
        ("ui.layersExpand", json!({"open": "no"}), "`open` must be true or false"),
        ("ui.layersExpand", json!({"ids": 7}), "`ids` must be an array of object ids, not 7"),
        ("ui.layersExpand", json!({"ids": [id, "a"]}), ids.as_str()),
        ("ui.perspectivePlane", json!({"plane": 1}), "`plane` must be a string"),
    ] {
        let given = run_ui_command(&mut app, command, &params);
        assert_eq!(given.and_then(Result::err).as_deref(), Some(refused), "{command} {params}");
        assert_eq!(state(&app), before, "{command} {params}");
    }
    for (command, params) in
        [("ui.layersExpand", json!({"ids": null, "open": null})), ("window.arrange.floatInWindow", json!({"index": null, "at": null}))]
    {
        run_ui_command(&mut app, command, &params).unwrap().unwrap();
    }
    assert_eq!(app.ui.floating.len(), 1, "the active document floats");
}

/// A command of a panel's menu refuses a value of another type, or one that is none of its choices, and changes nothing. With
/// a null it runs as it does without the param.
#[test]
fn a_panels_command_refuses_a_value_that_it_does_not_take() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let rectangle = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].clone();
    app.run("ui.docInfo.category", json!({"category": "fonts"})).unwrap();
    let state = |app: &mut VectorcraftApp| {
        let assets = app.run("assets.list", json!({})).unwrap()["assets"].as_array().unwrap().len();
        (app.ui.doc_info.category.clone(), app.ui.paragraph_hide_options, assets)
    };
    assert_eq!(state(&mut app), ("fonts".to_string(), false, 0));
    for (id, params, refused) in [
        ("ui.docInfo.category", json!({"category": 5}), "`category` must be a string"),
        ("ui.paragraph.show", json!({"option": "fontHeight"}), "unknown paragraph option \"fontHeight\""),
        ("ui.assetExport.add", json!({"multiple": "yes"}), "`multiple` must be true or false"),
        ("ui.links.goTo", json!({"id": "1"}), "`id` must be an object id, not \"1\""),
        ("ui.links.goTo", json!({"id": -1}), "`id` must be an object id, not -1"),
    ] {
        assert_eq!(app.run(id, params), Err(refused.to_string()), "{id}");
    }
    // An object that is no link, and one that does not exist.
    for id in [rectangle, json!(999_999)] {
        let refused = app.session.execute("links.goTo", &json!({"id": id})).unwrap_err().to_string();
        assert_eq!(app.run("ui.links.goTo", json!({"id": id})), Err(refused), "{id}");
    }
    assert_eq!(state(&mut app), ("fonts".to_string(), false, 0), "a refused value changes nothing");
    for (id, key) in [("ui.docInfo.category", "category"), ("ui.paragraph.show", "option"), ("ui.assetExport.add", "multiple")] {
        assert_eq!(app.run(id, json!({key: null})), Ok(Value::Null), "{id}");
    }
    // No link is selected.
    let omitted = app.run("ui.links.goTo", json!({}));
    assert!(omitted.is_err());
    assert_eq!(app.run("ui.links.goTo", json!({"id": null})), omitted);
    assert_eq!(state(&mut app), (String::new(), true, 1), "all categories, no options and one asset");
}

/// The app, engine and plug-ins describe their commands. Unlisted perspective preset and user library slots use the first
/// slot's description.
#[test]
fn a_command_is_described_by_the_app_the_engine_or_a_plug_in() {
    for (id, described) in [
        ("view.preciseCursors", true),
        ("ui.links.show", true),
        ("colorPanel.toggle_options", true),
        ("select.all", true),
        ("plugin.test.grow", true),
        ("window.userBrushLibrary11", true),
        ("ui.links.shw", false),
        ("ui.links", false),
        ("colorPanel.toggleOptions", false),
        ("window.userBrushLibrary011", false),
        ("file.reopenClosed6", false),
        ("select.recall26", false),
        ("ui.links.show1", false),
        ("plugin.grow", false),
    ] {
        assert_eq!(super::run::is_described(id), described, "{id}");
    }
}

/// A debug build panics on a command that succeeded and has no description, and on no other.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "no params text describes `ui.links.shw`")]
fn a_command_without_a_description_panics_when_it_succeeded() {
    assert_described("ui.links.show", &Ok(Value::Null));
    assert_described("ui.links.sorted", &Err("unknown command".to_string()));
    assert_described("ui.links.shw", &Ok(Value::Null));
}

/// A number with a leading zero or a sign names no command. The sixth saved perspective preset of a kind, which the menu with
/// its five slots leaves out, has a command, and it refuses a parameter as the ones in the menu do.
#[test]
fn a_numbered_command_runs_by_its_plain_numbers_only() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    for n in 1..=6 {
        app.run("perspective.presets.save", json!({"name": format!("Mine {n}"), "scale": [1, n + 1]})).unwrap();
    }
    app.ui.recent_files = vec!["/none/a.vectorcraft".to_string()];
    app.ui.recent_fonts = vec!["Inter".to_string()];
    let scale = |app: &mut VectorcraftApp| app.run("perspective.grid.get", json!({})).unwrap()["define"]["scale"].clone();
    for (id, refused) in [
        ("ui.perspectiveUserPreset2.06", "no such perspective grid preset"),
        ("ui.perspectiveUserPreset02.6", "no such perspective grid preset"),
        ("file.openRecent01", "no such recent file"),
        ("type.recentFont+1", "no such recent font"),
    ] {
        assert_eq!(app.run(id, json!({})), Err(refused.to_string()), "{id}");
    }
    let refused = check_params(&app.session, "ui.perspectiveUserPreset2.6", &json!({"nme": "Mine 6"}));
    assert_eq!(refused, Err("unknown parameter `nme`; the command takes no parameters".to_string()));
    assert_eq!(scale(&mut app), json!([1.0, 1.0]), "no preset was applied");
    app.run("ui.perspectiveUserPreset2.6", json!({})).unwrap();
    assert_eq!(scale(&mut app), json!([1.0, 7.0]));
}

/// The commands of a saved view and a saved selection have a plain number too. With a leading zero or a sign the id names no
/// command, and neither the view nor the selection changes.
#[test]
fn saved_views_and_selections_run_by_their_plain_numbers_only() {
    use craft_geom::Point;

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let saved = Point::new(25.0, 20.0);
    app.view_mut().unwrap().center = saved;
    app.run("view.saved.new", json!({"name": "Detail"})).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("select.save", json!({"name": "Rectangle"})).unwrap();

    let moved = Point::new(70.0, 60.0);
    app.view_mut().unwrap().center = moved;
    app.run("select.none", json!({})).unwrap();
    let selection = |app: &VectorcraftApp| app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect::<Vec<_>>();
    for (id, hint) in [
        ("view.goto01", ""),
        ("view.goto+1", ""),
        ("select.recall01", "; did you mean `select.recall`?"),
        ("select.recall+1", "; did you mean `select.recall`?"),
    ] {
        assert_eq!(app.run(id, json!({})), Err(format!("unknown command `{id}`{hint}")));
        assert_eq!(app.view().unwrap().center, moved, "{id}");
        assert_eq!(selection(&app).len(), 0, "{id}");
    }
    app.run("view.goto1", json!({})).unwrap();
    assert_eq!(app.view().unwrap().center, saved);
    app.run("select.recall1", json!({})).unwrap();
    assert_eq!(selection(&app), [id]);
}

#[test]
fn snapping_presets_apply_only_the_named_switches_and_track_custom_state() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let command = super::snapping_presets::COMMAND;
    let view = menu_nodes("View");
    let snapping = submenu_nodes(&view, "Snapping").unwrap();
    let presets = submenu_nodes(snapping, "Presets").unwrap();
    assert_eq!(command_rows(presets).iter().map(|(label, _, _)| *label).collect::<Vec<_>>(), vec!["Default", "Grid", "Pixel", "Glyph", "Custom"]);
    for (_, id, params) in command_rows(presets) {
        assert_eq!(insertable("View", "Preset", id, params), params["preset"] != "custom");
    }
    let history = app.session.active().unwrap().history.undo.len();
    app.ui.view.rulers = true;
    app.ui.view.grid = true;
    app.ui.view.snap_to_pixel = false;
    app.session.prefs.alignment_guides = false;
    let original = app.ui.view.clone();
    let flags = |v: &crate::state::ViewFlags| [v.smart_guides, v.snap_to_point, v.snap_to_grid, v.snap_to_pixel, v.snap_to_glyph];
    assert_eq!(app.run(command, json!({})).unwrap(), json!({"preset": "default"}));
    for (name, expected) in [
        ("grid", [false, false, true, false, false]),
        ("pixel", [false, false, false, true, false]),
        ("glyph", [true, false, false, false, true]),
        ("default", [true, true, false, false, false]),
    ] {
        assert_eq!(app.run(command, json!({"preset": name})).unwrap(), json!({"preset": name}));
        assert_eq!(flags(&app.ui.view), expected);
        for (_, id, params) in command_rows(presets) {
            let selected = params["preset"] == name;
            assert_eq!(checked(&app, id, params), Some(selected));
            assert_eq!(super::state::shown_state(&app, id, params), Some((params["preset"] != "custom", Some(selected))));
        }
        assert!(app.ui.view.rulers && app.ui.view.grid);
        assert!(!app.session.prefs.alignment_guides);
    }
    assert_eq!(app.ui.view, original, "returning to Default restores the five switches only");
    app.run("view.snapToGrid", json!({})).unwrap();
    assert_eq!(app.run(command, json!({})).unwrap(), json!({"preset": "custom"}));
    let custom = json!({"preset": "custom"});
    assert_eq!(super::state::shown_state(&app, command, &custom), Some((false, Some(true))));
    let before = app.ui.view.clone();
    for invalid in [custom, json!({"preset": "invalid"}), json!({"preset": "pixel", "grid": false}), json!({"preset": 1})] {
        assert!(app.run(command, invalid).is_err());
        assert_eq!(app.ui.view, before, "an invalid preset cannot change any switch");
    }
    assert_eq!(app.session.active().unwrap().history.undo.len(), history);
}

#[test]
fn the_type_menu_closes_a_submenu_when_its_row_scrolls_out_of_view() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }

    const SUBMENU: &str = "Insert Break Character";
    const CHILD: &str = "Forced Line Break";
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let text = app.run("text.create", json!({"x": 20, "y": 40, "text": "Point type"})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [text]})).unwrap();
    let mut menu = Panel::new(app, draw);
    menu.room(egui::vec2(800.0, 600.0)).frame();
    menu.click("Type");

    assert!(menu.seen_rect_role(SUBMENU, Role::MENU_ITEM).is_some(), "the Insert Break Character row starts visible");
    menu.hover(SUBMENU);
    menu.frame();
    assert!(menu.count_named(CHILD) > 0, "hovering opens the real submenu");

    let back = menu.part_rect_role("Type", Role::MENU, craft::ui::contract::STRIP_BACK).expect("the Type menu overflows");
    let forward = menu.part_rect_role("Type", Role::MENU, craft::ui::contract::STRIP_FORWARD).expect("the lower scrolling strip");
    let scrolled_out = |menu: &Panel| menu.count_named(SUBMENU) == 0 || menu.rect_role(SUBMENU, Role::MENU_ITEM).bottom() <= back.bottom();
    for _ in 0..80 {
        menu.advance(0.1);
        menu.frame_with(vec![egui::Event::PointerMoved(forward.center())]);
        if scrolled_out(&menu) {
            break;
        }
    }
    assert!(scrolled_out(&menu), "the Type menu scrolled the opener outside its visible rows");
    menu.frame();
    assert!(menu.part_rect_role("Type", Role::MENU, craft::ui::contract::STRIP_BACK).is_some(), "the parent menu remains open");
    assert_eq!(menu.count_named(CHILD), 0, "the submenu closes after its opener scrolls out");
}

#[test]
fn type_menu_offers_only_conversions_that_apply_to_selected_text() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }

    const TO_AREA: &str = "Convert To Area Type";
    const TO_POINT: &str = "Convert To Point Type";
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let point = app.run("text.create", json!({"x": 20, "y": 40, "text": "Point type"})).unwrap()["id"].clone();
    let area = app.run("text.create", json!({"x": 20, "y": 100, "text": "Area type", "area": {"width": 120, "height": 60}})).unwrap()["id"].clone();
    let rectangle = app.run("shape.rectangle", json!({"x": 160, "y": 40, "width": 40, "height": 40})).unwrap()["id"].clone();

    app.run("select.set", json!({"ids": [point.clone()]})).unwrap();
    let mut menu = Panel::new(app, draw);
    menu.click("Type");
    assert!(menu.menu_item_enabled(TO_AREA));
    assert!(!menu.shows_role(TO_POINT, Role::MENU_ITEM));
    menu.click_menu_item(TO_AREA);
    menu.click("Type");
    assert!(menu.menu_item_enabled(TO_POINT));
    assert!(!menu.shows_role(TO_AREA, Role::MENU_ITEM));
    menu.click_menu_item(TO_POINT);
    menu.click("Type");
    assert!(menu.menu_item_enabled(TO_AREA));
    assert!(!menu.shows_role(TO_POINT, Role::MENU_ITEM));
    menu.click("Type");

    menu.app().run("select.set", json!({"ids": [point.clone(), area]})).unwrap();
    menu.click("Type");
    assert!(menu.menu_item_enabled(TO_AREA));
    assert!(menu.menu_item_enabled(TO_POINT));
    menu.click("Type");

    menu.app().run("select.set", json!({"ids": []})).unwrap();
    menu.click("Type");
    assert!(!menu.shows_role(TO_AREA, Role::MENU_ITEM));
    assert!(!menu.shows_role(TO_POINT, Role::MENU_ITEM));
    menu.click("Type");

    menu.app().run("select.set", json!({"ids": [rectangle.clone()]})).unwrap();
    menu.click("Type");
    assert!(!menu.shows_role(TO_AREA, Role::MENU_ITEM));
    assert!(!menu.shows_role(TO_POINT, Role::MENU_ITEM));
    menu.click("Type");

    menu.app().run("select.set", json!({"ids": [rectangle, point]})).unwrap();
    let group = menu.app().run("object.group", json!({})).unwrap()["id"].clone();
    menu.app().run("select.set", json!({"ids": [group]})).unwrap();
    menu.click("Type");
    assert!(menu.menu_item_enabled(TO_AREA));
    assert!(!menu.shows_role(TO_POINT, Role::MENU_ITEM));
}

/// The Window menu keeps one check column: the labels of checked and unchecked panels, of plain
/// commands and of submenus all start at the same x.
#[test]
fn window_menu_labels_start_in_one_column() {
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let labels: Vec<String> = {
        let ctx = crate::testing::ui_context();
        model::refresh(&mut app, &ctx);
        let window = app.menus.bar.menus.iter().find(|m| m.title == "Window").unwrap();
        command_rows(&window.children).into_iter().filter(|(_, id, _)| *id == "window.panel").map(|(label, ..)| label.to_string()).collect()
    };
    let mut menu = Panel::new(app, draw);
    menu.click("Window");
    menu.frame();
    // A row that is on and one that is off, by the state of their drawn check marks.
    let state = |on: bool| labels.iter().find(|l| menu.shows(l) && menu.toggled(l) == Some(Mixed::Same(on))).cloned();
    let (on, off) = (state(true).expect("a checked Window panel"), state(false).expect("an unchecked Window panel"));
    let x = |label: &str, role: Role| {
        let row = menu.rect_role(label, role);
        menu.painted(label)
            .into_iter()
            .find(|r| row.contains(r.center()))
            .map(|r| r.min.x)
            .unwrap_or_else(|| panic!("{label} missing from its Window menu row in {:?}", menu.texts()))
    };
    let column = x(&on, Role::MENU_ITEM_CHECK_BOX);
    for (label, role) in
        [(off.as_str(), Role::MENU_ITEM_CHECK_BOX), ("New Window", Role::MENU_ITEM), ("Arrange", Role::MENU_ITEM), ("Workspace", Role::MENU_ITEM)]
    {
        let at = x(label, role);
        assert!((at - column).abs() < 0.5, "{label:?} starts at {at}, the checked {on:?} at {column}");
    }
}

/// A click away from the canvas builds the menus' states again once, at its release: the frame with its press keeps
/// them. A click whose press and release come in one host frame builds them once too, and so does a press on the tab
/// whose release comes on the canvas.
#[test]
fn a_click_away_from_the_canvas_rebuilds_the_menus_at_its_release() {
    use egui::accesskit::Role;
    if !crate::testing::in_own_process("menus::tests::a_click_away_from_the_canvas_rebuilds_the_menus_at_its_release") {
        return;
    }
    let (mut app, ctx) = settled_app();
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let before = app.menus.rebuilds;
        let raw = egui::RawInput { events, screen_rect: Some(screen), ..Default::default() };
        let out = crate::testing::app_frame(app, &ctx, raw);
        (app.menus.rebuilds - before, out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default())
    };
    let (_, nodes) = frame(&mut app, vec![]);
    // The shown panel's own tab: a click on it changes nothing the menus show.
    let tab = nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Tab && n.label() == Some("Properties") && n.is_selected() == Some(true))
        .and_then(|(_, n)| n.bounds())
        .map(|b| egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        .expect("the selected Properties tab in the default dock has bounds");
    assert!(!app.canvas_view().expect("the canvas is drawn").rect.contains(tab), "the tab is away from the canvas");
    let button = |pressed| egui::Event::PointerButton { pos: tab, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut app, vec![egui::Event::PointerMoved(tab)]);
    assert_eq!(frame(&mut app, vec![]).0, 0, "a frame with no input keeps the menus");
    assert_eq!(frame(&mut app, vec![button(true)]).0, 0, "the press keeps the menus");
    assert_eq!(frame(&mut app, vec![button(false)]).0, 1, "the release rebuilds them once");
    assert_eq!(frame(&mut app, vec![]).0, 0, "the frame after the click keeps them");
    // egui can hold back a release that came in the press's frame until the next pass.
    let one_frame = frame(&mut app, vec![button(true), button(false)]).0 + frame(&mut app, vec![]).0;
    assert_eq!(one_frame, 1, "a press and release in one frame rebuild them once");
    // While the Type tool edits text, a press on the tab still keeps the menus: only a press on the canvas moves the
    // caret.
    app.select_tool("type");
    frame(&mut app, vec![]);
    let at = app.canvas_view().expect("the canvas is drawn").rect.center();
    let on_canvas = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(&mut app, vec![egui::Event::PointerMoved(at), on_canvas(true)]);
    frame(&mut app, vec![on_canvas(false)]);
    frame(&mut app, vec![]);
    assert!(app.session.tool_wants_text(), "the click starts editing new type");
    frame(&mut app, vec![egui::Event::PointerMoved(tab)]);
    assert_eq!(frame(&mut app, vec![button(true)]).0, 0, "the press on the tab keeps the menus while editing");
    assert_eq!(frame(&mut app, vec![button(false)]).0, 1, "its release rebuilds them once");
    // A press on the tab that ends with a release on the canvas rebuilds them at that release.
    app.select_tool("selection");
    frame(&mut app, vec![]);
    frame(&mut app, vec![]);
    assert_eq!(frame(&mut app, vec![egui::Event::PointerMoved(tab), button(true)]).0, 0, "the press on the tab keeps the menus");
    let dock = crate::panel_docking::menu_key(&app.ui);
    // Move and release in the same pass so the tab drag does not start.
    let (rebuilds, _) = frame(&mut app, vec![egui::Event::PointerMoved(at), on_canvas(false)]);
    let pass = model::input_pass(&ctx);
    assert_eq!(app.canvas.pressed_at, Some(pass), "the canvas classifies the release as its input");
    assert_eq!(crate::panel_docking::menu_key(&app.ui), dock, "the release leaves the dock unchanged");
    assert_eq!(rebuilds, 1, "a release on the canvas after a press on the tab rebuilds them once");
}

/// A press away from the canvas waits for its own button's release, even if another button is pressed and released on
/// the canvas meanwhile. A click wholly on the canvas leaves the menu state unchanged.
#[test]
fn a_press_away_from_the_canvas_waits_for_its_own_buttons_release() {
    if !crate::testing::in_own_process("menus::tests::a_press_away_from_the_canvas_waits_for_its_own_buttons_release") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let pos = egui::pos2(10.0, 10.0);
    let event = |button, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    // Whether the pass counts input, given the canvas's classification of its pointer events.
    let counts = |app: &mut VectorcraftApp, events: Vec<egui::Event>, on_canvas: bool, canvas_presses: u8| {
        let before = model::last_press(app, &ctx);
        let mut counted = false;
        crate::testing::part_frame(app, &ctx, egui::RawInput { events, ..Default::default() }, |app, ui| {
            let pass = model::input_pass(ui.ctx());
            app.canvas.pressed_at = on_canvas.then_some(pass);
            app.canvas.pointer_presses_at = (canvas_presses != 0).then_some((pass, canvas_presses));
            counted |= model::last_press(app, ui.ctx()) != before;
        });
        counted
    };
    use egui::PointerButton::{Middle, Primary};
    let primary_bit = 1_u8 << (Primary as usize);
    let middle_bit = 1_u8 << (Middle as usize);
    assert!(!counts(&mut app, vec![event(Primary, true)], true, primary_bit), "a press on the canvas");
    assert!(!counts(&mut app, vec![event(Primary, false)], true, 0), "its release on the canvas");
    assert!(!counts(&mut app, vec![event(Primary, true)], false, 0), "a press away from the canvas");
    assert!(!counts(&mut app, vec![event(Middle, true)], true, middle_bit), "another button's press on the canvas");
    assert!(!counts(&mut app, vec![event(Middle, false)], true, 0), "that button's release on the canvas");
    assert!(counts(&mut app, vec![event(Primary, false)], true, 0), "the first button's release on the canvas");
    assert!(!counts(&mut app, vec![], false, 0), "the pass after it");
}

/// Native menu sync reads the release during the pass, and frame input reads it again after the pass ends.
#[test]
fn an_off_canvas_release_counts_once_across_reads_of_the_same_pass() {
    if !crate::testing::in_own_process("menus::tests::an_off_canvas_release_counts_once_across_reads_of_the_same_pass") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let raw = |pressed| egui::RawInput {
        events: vec![egui::Event::PointerButton {
            pos: egui::pos2(10.0, 10.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    crate::testing::part_frame(&mut app, &ctx, raw(true), |_, _| {});
    let before = model::last_press(&mut app, &ctx);
    let mut during = None;
    crate::testing::part_frame(&mut app, &ctx, raw(false), |app, ui| {
        during = model::last_press(app, ui.ctx());
    });
    assert!(during.is_some() && during != before, "the release counts during the pass");
    assert_eq!(model::last_press(&mut app, &ctx), during, "reading the release after the pass keeps the same value");
}

/// A release away from the canvas in a pass that asks for a rerun counts: the rerun's pass carries no events.
#[test]
fn an_off_canvas_release_counts_when_its_pass_is_rerun() {
    if !crate::testing::in_own_process("menus::tests::an_off_canvas_release_counts_when_its_pass_is_rerun") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0));
    let canvas = app.canvas_view().expect("the canvas is drawn").rect;
    let away = egui::pos2(canvas.center().x, (canvas.min.y - 1.0).max(0.0) / 2.0);
    assert!(!canvas.contains(away), "the point is away from the canvas");
    let button = |pressed| egui::Event::PointerButton { pos: away, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let frame = |app: &mut VectorcraftApp, events: Vec<egui::Event>, rerun: bool| {
        let mut passes = 0;
        crate::testing::part_frame(app, &ctx, egui::RawInput { events, screen_rect: Some(screen), ..Default::default() }, |app, ui| {
            passes += 1;
            app.tick(ui.ctx());
            app.ui(ui);
            if rerun && passes == 1 {
                ui.ctx().request_discard("menus test");
            }
        });
        passes
    };
    frame(&mut app, vec![egui::Event::PointerMoved(away), button(true)], false);
    let before = model::last_press(&mut app, &ctx);
    assert_eq!(frame(&mut app, vec![button(false)], true), 2, "the release's pass is rerun");
    assert_ne!(model::last_press(&mut app, &ctx), before, "the release counts");
}

/// The first counted key in a replacement context can arrive with the same pass number as the last counted key.
#[test]
fn counted_input_advances_when_a_replacement_context_reuses_a_pass_number() {
    if !crate::testing::in_own_process("menus::tests::counted_input_advances_when_a_replacement_context_reuses_a_pass_number") {
        return;
    }
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let count_key = |app: &mut VectorcraftApp, ctx: &egui::Context| {
        app.adopt_context(ctx);
        let key = egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let mut first = None;
        let mut out = ctx.run_ui(egui::RawInput { events: vec![key], ..Default::default() }, |ui| {
            first.get_or_insert_with(|| (ui.ctx().cumulative_pass_nr(), model::last_press(app, ui.ctx())));
        });
        out.textures_delta.clear();
        first.expect("egui ran the input pass")
    };
    let ctx = crate::testing::ui_context();
    assert_eq!(model::last_press(&mut app, &ctx), None, "no input has been counted yet");
    let (pass, token) = count_key(&mut app, &ctx);
    assert!(token.is_some(), "the first key counts");
    let fresh = crate::testing::ui_context();
    let (fresh_pass, fresh_token) = count_key(&mut app, &fresh);
    assert_eq!(fresh_pass, pass, "the replacement context reuses the same pass number");
    assert!(fresh_token.is_some() && fresh_token != token, "the key in the replacement context advances the counter");
}

/// A press on the canvas and a release away from it can share an input time. The release counts in its own pass.
#[test]
fn an_off_canvas_release_counts_in_a_new_pass_with_the_same_input_time() {
    if !crate::testing::in_own_process("menus::tests::an_off_canvas_release_counts_in_a_new_pass_with_the_same_input_time") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let raw = |pressed| egui::RawInput {
        time: Some(1.0),
        events: vec![egui::Event::PointerButton {
            pos: egui::pos2(10.0, 10.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let before = model::last_press(&mut app, &ctx);
    crate::testing::part_frame(&mut app, &ctx, raw(true), |app, ui| {
        let pass = model::input_pass(ui.ctx());
        app.canvas.pressed_at = Some(pass);
        app.canvas.pointer_presses_at = Some((pass, 1_u8 << (egui::PointerButton::Primary as usize)));
        assert_eq!(model::last_press(app, ui.ctx()), before, "the canvas press keeps the menus");
    });
    let before = model::last_press(&mut app, &ctx);
    crate::testing::part_frame(&mut app, &ctx, raw(false), |app, ui| {
        assert_ne!(model::last_press(app, ui.ctx()), before, "the release counts in its own pass");
    });
}

/// Show or Hide Panels, which the framework runs itself (Tab) with no app command, takes the check marks off the Window
/// menu's panel rows.
#[test]
fn hiding_the_panels_unchecks_the_window_rows() {
    use craft::ui::runtime::commands::{ChromeCommand, CommandSet as _, CommandState, FireSource};
    if !crate::testing::in_own_process("menus::tests::hiding_the_panels_unchecks_the_window_rows") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let checked_panels = |app: &VectorcraftApp| {
        app.menus
            .bar
            .items()
            .into_iter()
            .filter(|it| it.command.id == "window.panel" && app.menus.states.get(&it.command).and_then(CommandState::is_checked) == Some(true))
            .count()
    };
    assert!(checked_panels(&app) > 0, "a panel shows, and its Window row is checked");
    let raw = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))), ..Default::default() };
    crate::testing::part_frame(&mut app, &ctx, raw(), |app, ui| {
        craft::ui::runtime::commands::fire(ui.ctx(), CommandRef::new(ChromeCommand::TogglePanels.id()), FireSource::Menu);
        app.tick(ui.ctx());
        app.ui(ui);
    });
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert!(!crate::panel_docking::panels_shown(&app), "the panels are hidden");
    assert_eq!(checked_panels(&app), 0, "no Window row is checked while the panels are hidden");
}

/// A panel flyout opened or closed without a command or input updates its Window row's check mark.
#[test]
fn closing_a_panel_flyout_unchecks_its_window_row() {
    use craft::ui::runtime::commands::CommandState;
    if !crate::testing::in_own_process("menus::tests::closing_a_panel_flyout_unchecks_its_window_row") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let row = app
        .menus
        .bar
        .items()
        .into_iter()
        .find(|it| {
            it.command.id == "window.panel"
                && it.command.params["panel"]
                    .as_str()
                    .is_some_and(|panel| crate::panel_docking::layout_of(&app.ui).opens_in_flyout(&panel.to_owned()))
        })
        .expect("the default layout has an iconic panel's Window row")
        .command
        .clone();
    let checked = |app: &VectorcraftApp| app.menus.states.get(&row).and_then(CommandState::is_checked) == Some(true);
    app.ui.open_panel = Some(row.params["panel"].as_str().unwrap().to_owned());
    for _ in 0..2 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert!(checked(&app), "the Window row is checked while its panel shows in a flyout");
    app.ui.open_panel = None;
    for _ in 0..2 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert!(!checked(&app), "the Window row is unchecked after its panel's flyout closes");
}

#[test]
fn create_font_is_available_with_or_without_an_active_drawing() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let type_menu = menu_nodes("Type");
    assert!(command_rows(&type_menu).iter().any(|(_, id, _)| *id == "type.createFont"));
    assert!(enabled(&app, "type.createFont"), "Create Font can import into a new drawing");
    assert!(app.run("type.createFont", json!({"unexpected":true})).is_err());
    app.run("type.createFont", json!({})).unwrap();
    assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open));
    app.ui.font_studio = None;

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert!(enabled(&app, "type.createFont"));
    app.run("type.createFont", json!({})).unwrap();
    assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open));
}

/// In Standard Screen Mode Tab hides the panels, the toolbars and the Control bar, and the next Tab
/// shows them again.
#[test]
fn a_second_tab_shows_what_the_first_hid() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    assert_eq!(app.run("window.dock", json!({})).unwrap(), json!(false));
    app_frame(&mut app, &ctx, vec![]);
    assert!(crate::panel_docking::tab_hidden(&app));
    assert_eq!(app.run("window.dock", json!({})).unwrap(), json!(true), "the second Tab shows what the first hid");
    app_frame(&mut app, &ctx, vec![]);
    assert!(!crate::panel_docking::tab_hidden(&app));
}

/// With the toolbars hidden by Tab, choosing a tool in Help, or a tool's link in a tutorial Help
/// shows, marks nothing and the status bar says why.
#[test]
fn discover_says_why_a_tool_cannot_be_marked() {
    fn pass(ctx: &egui::Context, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| crate::panels::discover::show(app, ui));
        out.textures_delta.clear();
        out
    }
    fn texts(ctx: &egui::Context, app: &mut VectorcraftApp, events: Vec<egui::Event>) -> Vec<(String, egui::Rect)> {
        let out = pass(ctx, app, events);
        crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), transform * t.visual_bounding_rect()))
            .collect()
    }
    fn click(ctx: &egui::Context, app: &mut VectorcraftApp, label: &str) {
        texts(ctx, app, vec![]);
        let drawn = texts(ctx, app, vec![]);
        let pos = drawn.iter().find(|(t, _)| t == label).unwrap_or_else(|| panic!("`{label}` not drawn: {drawn:?}")).1.center();
        press_at(ctx, app, pos);
    }
    fn press_at(ctx: &egui::Context, app: &mut VectorcraftApp, pos: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for e in [egui::Event::PointerMoved(pos), button(true), button(false)] {
            pass(ctx, app, vec![e]);
        }
    }
    // A step's tool name is a link inside its sentence: the Link node named by its words.
    fn click_link(ctx: &egui::Context, app: &mut VectorcraftApp, name: &str) {
        ctx.enable_accesskit();
        pass(ctx, app, vec![]);
        let nodes = pass(ctx, app, vec![]).platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let link = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Link && n.label().is_some_and(|l| l == name));
        let b = link.and_then(|n| n.bounds()).unwrap_or_else(|| panic!("no link `{name}`"));
        press_at(ctx, app, egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32));
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    app.ui_ctx = Some(ctx.clone());
    // Tab hides the toolbars in the shell's next pass.
    app.run("window.dock", json!({})).unwrap();
    app_frame(&mut app, &ctx, vec![]);
    assert!(crate::panel_docking::tab_hidden(&app));
    let reason = app.run("learn.locateTool", json!({"tool": "rectangle"})).unwrap()["reason"].as_str().unwrap().to_string();

    let found = app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    let hit = found["results"].as_array().unwrap().iter().find(|hit| hit["kind"] == "tool" && hit["id"] == "rectangle").unwrap().clone();
    app.status("");
    click(&ctx, &mut app, hit["label"].as_str().unwrap());
    assert_eq!(app.ui.discover.selected.map(|i| app.ui.discover.results[i].id.as_str()), Some("rectangle"));
    assert!(app.ui.learn_locate.is_none());
    assert_eq!(app.ui.status, reason);

    let (tutorial, link) = crate::panels::learn::catalog::SKILLS
        .iter()
        .flat_map(|skill| skill.tutorials.iter())
        .find_map(|t| t.steps.iter().find_map(|s| s.tool_name()).map(|(_, name, _)| (t, name)))
        .unwrap();
    let found = app.run("help.discover.search", json!({"query": tutorial.title})).unwrap();
    let index = found["results"].as_array().unwrap().iter().position(|hit| hit["kind"] == "tutorial" && hit["id"] == tutorial.id).unwrap();
    app.run("help.discover.choose", json!({"index": index})).unwrap();
    app.status("");
    click_link(&ctx, &mut app, link);
    assert!(app.ui.learn_locate.is_none());
    assert_eq!(app.ui.status, reason);
}

/// A menu entry's shown path translates the menus' own names and keeps a Scripts folder's name, as
/// the menus draw it; Help shows that path.
#[test]
fn menu_entry_shown_paths_keep_script_folder_names() {
    let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let de = crate::i18n::Lang::from_code("de").unwrap();
    assert_ne!(crate::i18n::tr(de, "File"), "File");
    let script = json!({"path": "File/a.jsx"});
    // PLAN: assumed `cp(label, id, params)` and `sub(label, children)` build `Node`s
    let folder = vec![cp("a", crate::scripts_menu::COMMAND, script)];
    let items = vec![sub("Scripts", vec![sub("File", folder), cp("Other Script…", "ui.runScript", Value::Null)])];
    let mut out = vec![];
    crate::i18n::set_current(de);
    flatten(&app, &super::command_shortcuts(&app), vec!["File".into()], vec![crate::i18n::t("File").into()], &items, &mut out);
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let script = out.iter().find(|e| e.command.as_deref() == Some(crate::scripts_menu::COMMAND)).unwrap();
    assert_eq!(script.path, ["File", "Scripts", "File"]);
    assert_eq!(script.shown_path, [crate::i18n::tr(de, "File"), crate::i18n::tr(de, "Scripts"), "File"]);
}

#[test]
fn discover_results_show_the_current_shortcut_and_language_after_a_change() {
    // Help searches in the window's interface language.
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    // The keymap is the window's: its frame builds it, and builds it again with the shortcuts as they changed.
    let ctx = app.ui_ctx.clone().unwrap();
    app_frame(&mut app, &ctx, vec![]);
    let found = app.run("help.discover.search", json!({"query": "file.newDialog"})).unwrap();
    let index = found["results"].as_array().unwrap().iter().position(|hit| hit["id"] == "file.newDialog").unwrap();
    assert_eq!(found["results"][index]["shortcut"], "Cmd+N");
    app.run("help.discover.choose", json!({"index": index})).unwrap();
    app.run("window.panel.close", json!({"panel": "discover"})).unwrap();
    app.run("shortcuts.set", json!({"id": "file.newDialog", "shortcut": "Cmd+Alt+Shift+F9"})).unwrap();
    app_frame(&mut app, &ctx, vec![]);

    let reopened = app.run("help.discover", json!({})).unwrap();
    assert_eq!(reopened["query"], "file.newDialog");
    assert_eq!(reopened["selected"], index);
    assert_eq!(reopened["results"][index]["id"], "file.newDialog");
    assert_eq!(reopened["results"][index]["shortcut"], "Cmd+Alt+Shift+F9");
    let picked = app.run("help.discover.choose", json!({"index": index})).unwrap();
    assert_eq!(picked["result"]["shortcut"], "Cmd+Alt+Shift+F9");
    assert_eq!(picked["location"]["shortcut"], "Cmd+Alt+Shift+F9");

    app.run("shortcuts.set", json!({"id": "file.newDialog", "shortcut": "Cmd+Alt+Shift+F8"})).unwrap();
    app_frame(&mut app, &ctx, vec![]);
    let text = crate::tests_labels::painted_text(&mut app, crate::panels::discover::show);
    // PLAN: assumed `keymap::chord_text(&str) -> String`, the text the chord shows as
    assert!(text.contains(&crate::keymap::chord_text("Cmd+Alt+Shift+F8")), "{text}");
    assert!(!text.contains(&crate::keymap::chord_text("Cmd+Alt+Shift+F9")), "{text}");

    let de = crate::i18n::Lang::from_code("de").unwrap();
    assert_ne!(crate::i18n::tr(de, "New…"), "New…");
    crate::i18n::set_current(de);
    let back = app.run("help.discover.back", json!({})).unwrap();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(back["query"], "file.newDialog");
    assert_eq!(back["results"][index]["label"], crate::i18n::tr(de, "New…"));
    assert_eq!(back["results"][index]["path"][0], crate::i18n::tr(de, "File"));
}

fn app_with_minimized_help() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let panel = crate::panels::discover::ID;
    app.run("window.panel", json!({"panel": panel})).unwrap();
    assert!(crate::panel_docking::panel_body_shown(&app, panel));
    app.run("window.panel.minimize", json!({"panel": panel, "minimized": true})).unwrap();
    assert!(!crate::panel_docking::panel_body_shown(&app, panel));
    app
}

#[test]
fn opening_help_expands_the_minimized_panel() {
    let mut app = app_with_minimized_help();
    app.run("help.discover", json!({})).unwrap();
    assert!(crate::panel_docking::panel_body_shown(&app, crate::panels::discover::ID));
}

#[test]
fn searching_help_expands_the_minimized_panel() {
    let mut app = app_with_minimized_help();
    let found = app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    assert!(crate::panel_docking::panel_body_shown(&app, crate::panels::discover::ID));
    assert_eq!(found["query"], "rectangle");
    assert!(found["results"].as_array().unwrap().iter().any(|hit| hit["id"] == "rectangle"));
}

#[test]
fn choosing_a_help_result_and_going_back_expand_the_minimized_panel() {
    let mut app = app_with_minimized_help();
    let panel = crate::panels::discover::ID;
    app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    for (command, params, selected) in [("help.discover.choose", json!({"index": 0}), Some(0)), ("help.discover.back", json!({}), None)] {
        app.run("window.panel.minimize", json!({"panel": panel, "minimized": true})).unwrap();
        app.run(command, params).unwrap();
        assert!(crate::panel_docking::panel_body_shown(&app, panel), "{command}");
        assert_eq!(app.ui.discover.selected, selected, "{command}");
    }
}

/// The Document Bar is on in Touch and off elsewhere until its command sets it, and each workspace keeps its setting.
/// Touch layouts saved without the field show the bar.
#[test]
fn the_document_bar_is_on_in_touch_and_kept_with_each_workspace() {
    use crate::workspaces::{ESSENTIALS, TOUCH, WorkspaceRecord, document_bar_on, reset, save_as, switch};
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let on = |app: &VectorcraftApp| checked(app, "window.documentBar", &Value::Null);
    assert_eq!(on(&app), Some(false), "off in Essentials");
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(on(&app), Some(true), "on in Touch");
    // A workspace saved from Touch keeps the bar.
    save_as(&mut app.ui, "Tablet").unwrap();
    assert_eq!(on(&app), Some(true), "on in the workspace saved from Touch");
    switch(&mut app, ESSENTIALS).unwrap();
    assert_eq!(on(&app), Some(false), "Essentials stays without it");
    // The command sets it for one workspace.
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(run_ui_command(&mut app, "window.documentBar", &Value::Null).unwrap().unwrap(), json!(false));
    switch(&mut app, "Tablet").unwrap();
    assert_eq!(on(&app), Some(true), "Tablet keeps its own setting");
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(on(&app), Some(false), "Touch remembers it was turned off");
    let restored: crate::state::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
    assert!(!document_bar_on(&restored), "and so do the preferences");
    reset(&mut app);
    assert_eq!(on(&app), Some(true), "Reset brings it back");
    // Saving a new workspace leaves the setting with the one it was saved from.
    assert_eq!(run_ui_command(&mut app, "window.documentBar", &Value::Null).unwrap().unwrap(), json!(false));
    save_as(&mut app.ui, "Without").unwrap();
    assert_eq!(on(&app), Some(false), "the workspace saved starts with the setting");
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(on(&app), Some(false), "Touch keeps it off after a workspace was saved from it");
    reset(&mut app);
    // The same when Touch already holds changes from an earlier switch.
    switch(&mut app, ESSENTIALS).unwrap();
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(run_ui_command(&mut app, "window.documentBar", &Value::Null).unwrap().unwrap(), json!(false));
    save_as(&mut app.ui, "Without 2").unwrap();
    switch(&mut app, TOUCH).unwrap();
    assert_eq!(on(&app), Some(false), "changes kept earlier take the setting too");
    reset(&mut app);
    // Settings from before the field: Touch as it was left, and the state the app was closed in.
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    saved.as_object_mut().unwrap().remove("document_bar");
    let older = serde_json::from_value::<crate::state::UiState>(saved).unwrap().sanitized();
    assert!(document_bar_on(&older), "Touch from before the field shows it");
    let older: WorkspaceRecord = serde_json::from_value(json!({"name": "Old workspace"})).unwrap();
    assert_eq!(older.document_bar, None);
    let window = menu_nodes("Window");
    let toolbars = submenu_nodes(&window, "Toolbars").unwrap();
    assert!(command_rows(toolbars).iter().any(|(label, id, _)| (*label, *id) == ("Document Bar", "window.documentBar")));
}

/// No application menu in the window (as in Illustrator): the bar starts at File.
#[test]
fn the_bar_starts_at_file() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    crate::menus::model::refresh(&mut app, &ctx);
    // PLAN: assumed `app.menus.laid` is the `craft::menu::MenuBar` laid out for the window
    let titles: Vec<&str> = app.menus.laid.menus.iter().map(|menu| menu.title.as_str()).collect();
    assert_eq!(titles, ["File", "Edit", "Object", "Type", "Select", "Effect", "View", "Window", "Help"]);
}

#[test]
fn names_in_menus_are_not_interface_labels() {
    for (id, label) in [
        ("file.openRecent1", "Layers.svg"),
        ("file.reopenClosed1", "Layers"),
        ("view.goto2", "Layers"),
        ("type.recentFont1", "Regular"),
        ("text.setStyle", "Black"),
        ("window.workspace", "Layers"),
        ("plugin.dialog", "Group"),
        ("window.userSwatchLibrary3", "Default"),
    ] {
        assert!(shows_a_name(id, label), "{id} {label}");
    }
    for (id, label) in
        [("object.group", "Group"), ("window.workspace", "Essentials"), ("effect.apply", "Drop Shadow"), ("file.reopenClosed", "Last Closed")]
    {
        assert!(!shows_a_name(id, label), "{id} {label}");
    }
}

/// Type › Optical Margin Alignment menu check uses `shared_text_flag`; mixed values stay unchecked.
#[test]
fn optical_margin_alignment_menu_unchecked_when_shared_flag_none() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let off = app.run("text.create", json!({"x": 10, "y": 40, "text": "Off"})).unwrap()["id"].clone();
    let on = app.run("text.create", json!({"x": 10, "y": 80, "text": "On"})).unwrap()["id"].clone();
    app.run("type.opticalMarginAlignment", json!({"on": true, "id": on})).unwrap();
    app.run("select.set", json!({"ids": [off, on]})).unwrap();
    let id = "type.opticalMarginAlignment";
    assert_eq!(crate::panels::character::shared_text_flag(&app, |t| t.optical_margin), None);
    assert_eq!(checked(&app, id, &Value::Null), Some(false));
    app.run("select.set", json!({"ids": [on]})).unwrap();
    assert_eq!(checked(&app, id, &Value::Null), Some(true));
}

/// Type › Orientation menu checks use `shared_text_flag`; mixed values leave both unchecked.
#[test]
fn type_orientation_menu_unchecked_when_shared_vertical_none() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let h = app.run("text.create", json!({"x": 10, "y": 40, "text": "H"})).unwrap()["id"].clone();
    let v = app.run("text.create", json!({"x": 10, "y": 80, "text": "V", "vertical": true})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [h, v]})).unwrap();
    assert_eq!(crate::panels::character::shared_text_flag(&app, |t| t.vertical), None);
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(false));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
    app.run("select.set", json!({"ids": [v]})).unwrap();
    assert_eq!(checked(&app, "type.orientation.vertical", &Value::Null), Some(true));
    assert_eq!(checked(&app, "type.orientation.horizontal", &Value::Null), Some(false));
}

#[test]
fn panel_ids_are_case_insensitive_and_labels_work() {
    assert_eq!(normalize_panel("layers"), Some("layers"));
    assert_eq!(normalize_panel("Layers"), Some("layers"));
    assert_eq!(normalize_panel("LAYERS"), Some("layers"));
    assert_eq!(normalize_panel("Swatches"), Some("swatches"));
    assert_eq!(normalize_panel("swatches"), Some("swatches"));
    assert_eq!(normalize_panel("Color Guide"), Some("colorGuide"));
    assert_eq!(normalize_panel("colorguide"), Some("colorGuide"));
    assert_eq!(normalize_panel("  Stroke  "), Some("stroke"));
    assert_eq!(normalize_panel("nope"), None);

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.run("window.panel", json!({"panel": "Layers"})).unwrap();
    assert!(crate::panel_docking::showing(&app.ui, "layers"));
    app.run("window.panel", json!({"panel": "Swatches"})).unwrap();
    assert!(crate::panel_docking::showing(&app.ui, "swatches"));
    assert!(checked(&app, "window.panel", &json!({"panel": "Swatches"})).unwrap());
    assert!(app.run("window.panel", json!({"panel": "nope"})).is_err());
    // A collapsed dock pops the panel out of its icon, by canonical id.
    crate::panel_docking::collapse_dock(&mut app, Some(true)).unwrap();
    app.run("window.panel", json!({"panel": "Layers"})).unwrap();
    assert_eq!(app.ui.open_panel.as_deref(), Some("layers"));
    assert!(checked(&app, "window.panel", &json!({"panel": "Layers"})).unwrap());
}

/// The in-window Edit menu draws Undo and Redo with the step's name, as the History panel lists it.
#[test]
fn the_edit_menu_draws_undo_and_redo_with_the_step_name() {
    use crate::tests::panel_harness::Panel;
    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut menu = Panel::new(app_with_a_rectangle(), draw);
    menu.click("Edit");
    assert!(menu.shows("Undo Rectangle"), "the Undo row names the step");
    assert!(!menu.shows("Undo"), "no bare Undo row");
    menu.click("Edit");
    menu.app().run("edit.undo", json!({})).unwrap();
    menu.click("Edit");
    assert!(menu.shows("Redo Rectangle"), "the Redo row names the step");
}

/// The canvas context menu's Undo and Redo rows name the step, as the Edit menu's do.
#[test]
fn the_context_menu_names_the_undo_and_redo_step() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = app_with_a_rectangle();
    let labels = |app: &VectorcraftApp| {
        let mut nodes = context_items(app);
        crate::menus::shown_labels(app, &mut nodes);
        command_rows(&nodes).into_iter().map(|(label, id, _)| (id.to_string(), label.to_string())).collect::<Vec<_>>()
    };
    let shown = labels(&app);
    assert!(shown.contains(&("edit.undo".to_string(), "Undo Rectangle".to_string())), "{shown:?}");
    app.run("edit.undo", json!({})).unwrap();
    let shown = labels(&app);
    assert!(shown.contains(&("edit.redo".to_string(), "Redo Rectangle".to_string())), "{shown:?}");
}

#[test]
fn change_case_from_the_menu_keeps_the_selection_after_a_dialog_preview_reflows_text() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc\nDddd\nEeee", "size": 12, "area": {"width": 150, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"ids": [a, b], "autoLeading": 20})).unwrap();
    let mut expected = case_text(&app, b).plain_text();
    assert!(expected.as_bytes()[1].is_ascii_lowercase());
    let upper = expected[1..2].to_ascii_uppercase();
    expected.replace_range(1..2, &upper);

    app.session.select_tool("type", app.view_info()).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 1, "caret": 2}));
    let mut preview = crate::dialogs::preview::LivePreview::default();
    preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 120})).unwrap().unwrap();
    preview.keep_outside_edits(&mut app);
    let (frame, start, _) = crate::panels::character::text_editing_shown(&app).unwrap();
    assert_eq!(frame, vectorcraft_doc::NodeId(b));
    assert!(start > 1);

    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(case_text(&app, b).plain_text(), expected);
    assert_eq!(crate::panels::character::text_editing_shown(&app), Some((vectorcraft_doc::NodeId(b), 1, 2)));
}

/// Type > Change Case while type waits to be laid out in fonts that changed: the characters the
/// Type tool selects change, and stay selected, though the new layout gives them other offsets in
/// their frame. A preview of a font under the pointer is dismissed first.
#[test]
fn change_case_from_the_menu_changes_the_selected_characters_after_the_fonts_change() {
    if !crate::testing::in_own_process("menus::tests::change_case_from_the_menu_changes_the_selected_characters_after_the_fonts_change") {
        return;
    }
    for (family, hover) in [("Casefonts Offset Sans", false), ("Casefonts Hover Sans", true)] {
        let (mut app, frames, story) = story_before_its_font(family);
        let b = frames[1];
        let (at, word) = words_of(&app, b)[0].clone();
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": at, "caret": at + word.len()}));
        if hover {
            let shown = craft::behavior::Preview::Shows("Source Serif 4".into());
            crate::font_menu::apply_preview(&mut app, egui::Id::unique("font hover"), shown, None);
            assert!(app.session.in_interaction(), "the preview is open");
        }
        add_font_elsewhere(family);
        invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
        assert_eq!(joined(&app, &frames), story.replace(&word, &word.to_uppercase()), "only the selected word changes");
        let now = case_text(&app, b).plain_text().find(&word.to_uppercase()).expect("the word is still in the second frame");
        assert!(now > at, "the new layout moves the word in its frame: {at} and {now}");
        assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(b), now, now + word.len())));
    }
}

#[test]
fn explicit_font_refresh_preserves_the_type_range_during_font_hover() {
    if !crate::testing::in_own_process("menus::tests::explicit_font_refresh_preserves_the_type_range_during_font_hover") {
        return;
    }
    let family = "Casefonts Explicit Refresh Hover Sans";
    let (mut app, frames, story) = story_before_its_font(family);
    let b = frames[1];
    let (at, word) = words_of(&app, b)[0].clone();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": at, "caret": at + word.len()}));
    let history = app.session.active().unwrap().history.undo.len();
    let owner = egui::Id::unique("font hover refresh");
    crate::font_menu::apply_preview(&mut app, owner, craft::behavior::Preview::Shows("Source Serif 4".into()), None);
    assert!(app.session.in_interaction(), "the preview is open");

    add_font_elsewhere(family);
    let reply = app.run("text.rescanFonts", json!({})).unwrap();
    let (frame, start, end) = crate::panels::character::text_editing(&app).expect("the editable range is retained");
    let shown = case_text(&app, frame.0).plain_text();
    assert_eq!(shown.get(start..end), Some(word.as_str()), "the selected word survives the actual font refresh");
    assert!(reply["warning"].is_null());
    assert!(!app.session.in_interaction(), "the font hover has ended before refreshing the fonts");
    assert!(app.font_preview_owner.is_none());
    assert_eq!(app.session.active().unwrap().history.undo.len(), history, "font refresh and hover do not add history");
    assert_eq!(joined(&app, &frames), story);
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(joined(&app, &frames), story.replace(&word, &word.to_uppercase()));
}

/// Type > Change Case while type waits to be laid out in fonts that changed: when the new layout
/// flows the selected characters into the next frame, the Type tool edits that frame, and they
/// change there, not the whole frame they left. The anchor stays at the end it was at.
#[test]
fn change_case_from_the_menu_follows_the_selected_characters_after_the_fonts_change() {
    const FAMILY: &str = "Casefonts Flow Sans";
    if !crate::testing::in_own_process("menus::tests::change_case_from_the_menu_follows_the_selected_characters_after_the_fonts_change") {
        return;
    }
    let (mut app, frames, story) = story_before_its_font(FAMILY);
    let [_, b, c] = frames;
    let (at, word) = words_of(&app, b).pop().unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": at + word.len(), "caret": at}));
    add_font_elsewhere(FAMILY);
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(joined(&app, &frames), story.replace(&word, &word.to_uppercase()), "only the selected word changes");
    let now = case_text(&app, c).plain_text().find(&word.to_uppercase()).expect("the word flowed into the third frame");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(c), now, now + word.len())));
    let o = app.session.tool_options();
    assert_eq!((&o["anchor"], &o["caret"]), (&json!(now + word.len()), &json!(now)));
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(c)]);
}

/// Type > Change Case changes nothing, and the status bar says why, when the fonts changed and the
/// new layout splits the selected characters between two frames or flows them into a locked one.
#[test]
fn change_case_from_the_menu_stops_when_the_fonts_move_the_characters_out_of_reach() {
    if !crate::testing::in_own_process("menus::tests::change_case_from_the_menu_stops_when_the_fonts_move_the_characters_out_of_reach") {
        return;
    }
    for (family, locked) in [("Casefonts Locked Sans", true), ("Casefonts Split Sans", false)] {
        let (mut app, frames, story) = story_before_its_font(family);
        let [_, b, c] = frames;
        let words = words_of(&app, b);
        let (last, word) = words.last().unwrap().clone();
        if locked {
            app.run("object.lock", json!({"ids": [c]})).unwrap();
            app.run("select.set", json!({"ids": [b]})).unwrap();
        }
        let from = if locked { last } else { words[0].0 };
        app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": from, "caret": last + word.len()}));
        add_font_elsewhere(family);
        invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
        assert!(case_text(&app, c).plain_text().contains(&word), "{word} flowed into the third frame");
        assert_eq!(joined(&app, &frames), story, "no character changes");
        assert_eq!(app.ui.status, "The selected characters moved to another frame when the type was laid out again. Select them again.");
    }
}

/// After Select All in threaded text, Type > Change Case changes the whole story also while its
/// type waits to be laid out in fonts that changed.
#[test]
fn change_case_from_the_menu_after_select_all_changes_the_story_after_the_fonts_change() {
    const FAMILY: &str = "Casefonts Story Sans";
    if !crate::testing::in_own_process("menus::tests::change_case_from_the_menu_after_select_all_changes_the_story_after_the_fonts_change") {
        return;
    }
    let (mut app, frames, story) = story_before_its_font(FAMILY);
    app.session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    add_font_elsewhere(FAMILY);
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(joined(&app, &frames), story.to_uppercase());
    assert_eq!(crate::panels::character::text_story(&app), Some(frames.map(vectorcraft_doc::NodeId).to_vec()), "the story stays selected");
}

/// Preferences › Type › Number of Recent Fonts (#394): Type › Recent Fonts lists that many.
#[test]
fn number_of_recent_fonts_sets_how_many_are_listed() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.ui.recent_fonts = (1..=15).map(|i| format!("Font {i}")).collect();
    let listed = |app: &VectorcraftApp| RECENT_FONT_IDS.iter().filter(|id| enabled(app, id)).count();
    assert_eq!(listed(&app), 10, "10 by default");
    for n in [15, 2] {
        app.run("prefs.set", json!({"key": "recentFontsCount", "value": n})).unwrap();
        assert_eq!(listed(&app), n);
    }
    assert_eq!(dynamic_label(&app, "type.recentFont2", "Recent Font"), "Font 2");
    assert!(app.run("type.recentFont3", json!({})).is_err(), "past the count");
}

/// Type › Recent Fonts shows one row per font used, however many Preferences › Type › Number of Recent Fonts allows,
/// and a disabled "No Recent Fonts" row while no font has been used. With no document open, the fonts stay listed,
/// dimmed.
#[test]
fn recent_fonts_lists_only_the_fonts_used() {
    use crate::tests::panel_harness::Panel;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }
    fn open(menu: &mut Panel) {
        menu.click("Type");
        menu.click("Recent Fonts");
    }

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let mut menu = Panel::new(app, draw);
    open(&mut menu);
    assert_eq!(menu.count_named("—"), 0, "no empty slots");
    assert!(!menu.menu_item_enabled(slots::NO_RECENT_FONTS));
    menu.click("Type");

    menu.app().ui.recent_fonts = vec!["Font A".into(), "Font B".into()];
    menu.app().run("prefs.set", json!({"key": "recentFontsCount", "value": 10})).unwrap();
    open(&mut menu);
    assert_eq!(menu.count_named("—"), 0, "no empty slots past the fonts used");
    assert!(!menu.shows(slots::NO_RECENT_FONTS));
    assert!(menu.menu_item_enabled("Font A") && menu.menu_item_enabled("Font B"));
    menu.click("Type");

    menu.app().run("file.close", json!({})).unwrap();
    open(&mut menu);
    assert!(!menu.menu_item_enabled("Font A") && !menu.menu_item_enabled("Font B"), "listed, dimmed");
    assert_eq!(menu.count_named("—"), 0);
    assert!(!menu.shows(slots::NO_RECENT_FONTS));
}

#[test]
fn every_bound_menu_command_exists() {
    fn walk(nodes: &[Node], bad: &mut Vec<String>) {
        for n in nodes {
            match n {
                Node::Item(it) => {
                    let id = it.command.id.as_str();
                    // A Coming Soon row (`TODO`) or a placeholder is bound to no command.
                    if !unbound(id)
                        && vectorcraft_engine::find_command(id).is_none()
                        && !UI_COMMANDS.iter().any(|c| c.0 == id)
                        && !id.starts_with("object.path.")
                    {
                        bad.push(id.to_string());
                    }
                }
                Node::Submenu { children, .. } => walk(children, bad),
                _ => {}
            }
        }
    }
    let mut bad = vec![];
    for (_, children) in menu_tree() {
        walk(&children, &mut bad);
    }
    assert!(bad.is_empty(), "menu items bound to unknown commands: {bad:?}");
}

/// File › Open With and Object › Plug-ins stay in the laid-out bar with nothing of their kind installed, showing a
/// disabled row that says so. Plug-ins are process-wide and other tests install some, so each list is checked only
/// while it holds none of its own rows.
#[test]
fn plugin_lists_show_a_disabled_row_when_nothing_is_installed() {
    fn submenu<'a>(nodes: &'a [Node], english: &str) -> Option<&'a [Node]> {
        nodes.iter().find_map(|n| match n {
            Node::Submenu { label, english: e, children, .. } if e.as_deref().unwrap_or(label) == english => Some(children.as_slice()),
            _ => None,
        })
    }
    fn placeholder_off(nodes: &[Node], text: &str) -> bool {
        nodes.iter().any(|n| matches!(n, Node::Item(it) if it.command.id == PLACEHOLDER && it.command.params["label"] == text && !it.enabled))
    }
    fn lists(nodes: &[Node], id: &str) -> bool {
        nodes.iter().any(|n| match n {
            Node::Item(it) => it.command.id == id,
            Node::Submenu { children, .. } => lists(children, id),
            _ => false,
        })
    }
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let ctx = crate::testing::ui_context();
    crate::menus::model::refresh(&mut app, &ctx);
    let menu = |english: &str| {
        app.menus.laid.menus.iter().find(|m| m.english.as_deref().unwrap_or(&m.title) == english).map(|m| m.children.as_slice()).unwrap_or_default()
    };

    let open_with = submenu(menu("File"), "Open With").expect("File › Open With is in the bar");
    if !lists(open_with, "file.openWith") {
        assert!(placeholder_off(open_with, crate::dialogs::plugin::NO_IMPORTERS), "{open_with:?}");
    }
    let plugins = submenu(menu("Object"), "Plug-ins").expect("Object › Plug-ins is in the bar");
    if !lists(plugins, "plugin.dialog") {
        assert!(placeholder_off(plugins, crate::dialogs::plugin::NO_FILTERS), "{plugins:?}");
    }

    // Whatever is installed: the layout keeps an empty list's row, and the submenu that holds only that row.
    let row = |nodes: &[Node], text: &str| nodes.iter().any(|n| matches!(n, Node::Item(it) if it.command.id == PLACEHOLDER && it.label == text));
    let mut empty = vec![
        sub("Open With", vec![placeholder(crate::dialogs::plugin::NO_IMPORTERS)]),
        placeholder(crate::dialogs::plugin::NO_FILTERS),
        Sep,
        c("Reload Plug-ins", "plugin.reload"),
    ];
    craft::menu::tidy(&mut empty);
    assert!(submenu(&empty, "Open With").is_some_and(|o| row(o, crate::dialogs::plugin::NO_IMPORTERS)), "{empty:?}");
    assert!(row(&empty, crate::dialogs::plugin::NO_FILTERS), "{empty:?}");
}

/// A command reports the same failed valid tool choice as `tool.select`, rather than success
/// with the old tool. The existing failure hook exercises the activation error boundary.
#[test]
fn selection_tools_toggle_propagates_a_failed_valid_choice() {
    let failure = "selection tool choice failed";
    let mut failures = Vec::new();
    for (from, to) in [("selection", "directSelection"), ("directSelection", "selection")] {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        assert!(vectorcraft_tools::tool_info(from).is_some() && vectorcraft_tools::tool_info(to).is_some());
        app.run("tool.select", json!({"tool": from})).unwrap();
        // The real successful command chooses the other valid selection tool.
        assert_eq!(app.run("tool.switchSelectionTools", json!({})).unwrap(), json!({"tool": to}));
        app.run("tool.select", json!({"tool": from})).unwrap();
        app.ui.touch_drawing_tool = Some("paintbrush".into());
        let snapshot = |app: &VectorcraftApp| {
            let st = app.session.active().unwrap();
            (serde_json::to_value(st.doc.as_ref()).unwrap(), st.selection.clone(), st.history.undo.len(), st.history.redo.len())
        };
        let before = snapshot(&app);
        let groups = app.ui.group_tool.clone();
        let drawing = app.ui.touch_drawing_tool.clone();
        app.fail_next_tool_choice = Some(failure.into());
        let result = app.run("tool.switchSelectionTools", json!({}));
        assert!(app.fail_next_tool_choice.is_none(), "the valid activation consumed the failure hook");
        assert_eq!(app.session.tool_id(), from, "a failed choice keeps the current tool");
        assert_eq!(snapshot(&app), before, "failed choice preserves document, selection and history");
        assert_eq!(app.ui.group_tool, groups, "failed choice does not remember the requested tool");
        assert_eq!(app.ui.touch_drawing_tool, drawing);
        // The hook is one-shot: ordinary success and the return direction still work afterwards.
        assert_eq!(app.run("tool.switchSelectionTools", json!({})).unwrap(), json!({"tool": to}));
        assert_eq!(app.run("tool.switchSelectionTools", json!({})).unwrap(), json!({"tool": from}));
        assert_eq!(snapshot(&app), before, "successful selection toggles do not edit the artwork");
        failures.push(result);
    }
    assert_eq!(failures, vec![Err(failure.to_string()), Err(failure.to_string())], "both failed valid choices must reach the command caller");
}

/// The View menu rows whose label names what they do (Hide Rulers and Show Rulers, Hide Grid and Show Grid, Preview and
/// Outline) draw no check mark in either state, while Snap to Point, which keeps one label, shows a check that is on
/// or off.
#[test]
fn show_and_hide_rows_draw_no_check_mark() {
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.ui.view.rulers = true;
    app.ui.view.grid = true;
    app.ui.view.snap_to_point = true;
    app.run("view.outline", json!({})).unwrap();
    let mut menu = Panel::new(app, draw);
    menu.click("View");
    for label in ["Hide Grid", "Preview"] {
        assert!(menu.shows(label), "{label} in {:?}", menu.texts());
        assert_eq!(menu.toggled(label), None, "{label} draws no check mark");
    }
    assert_eq!(menu.toggled("Snap to Point"), Some(Mixed::Same(true)), "a row with one label keeps its check");
    menu.click("Rulers");
    assert!(menu.shows("Hide Rulers"), "{:?}", menu.texts());
    assert_eq!(menu.toggled("Hide Rulers"), None, "Hide Rulers draws no check mark");
    menu.click_menu_item("Hide Rulers");
    assert!(!menu.app().ui.view.rulers, "the row hides the rulers");
    menu.app().ui.view.grid = false;
    menu.app().ui.view.snap_to_point = false;
    menu.app().run("view.outline", json!({})).unwrap();
    menu.click("View");
    for label in ["Show Grid", "Outline"] {
        assert!(menu.shows(label), "{label} in {:?}", menu.texts());
        assert_eq!(menu.toggled(label), None, "{label} draws no check mark");
    }
    assert_eq!(menu.toggled("Snap to Point"), Some(Mixed::Same(false)), "a row with one label shows it is off");
    menu.click("Rulers");
    assert!(menu.shows("Show Rulers"), "{:?}", menu.texts());
    assert_eq!(menu.toggled("Show Rulers"), None, "Show Rulers draws no check mark");
}

/// Changing the preference updates a kept menu immediately; clicking still toggles the same state.
#[test]
fn checkmark_preference_keeps_show_and_hide_labels_fixed() {
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;

    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.ui.view.grid = true;
    let mut menu = Panel::new(app, draw);
    menu.click("View");
    assert!(menu.shows("Hide Grid"));
    assert_eq!(menu.toggled("Hide Grid"), None);
    menu.app().run("prefs.set", json!({"key": "menuToggleCheckmarks", "value": true})).unwrap();
    menu.frame();
    assert!(menu.shows("Show Grid"));
    assert_eq!(menu.toggled("Show Grid"), Some(Mixed::Same(true)));
    menu.click("Show Grid");
    assert!(!menu.app().ui.view.grid);
    menu.click("View");
    assert_eq!(menu.toggled("Show Grid"), Some(Mixed::Same(false)));
    menu.app().run("prefs.set", json!({"key": "menuToggleCheckmarks", "value": false})).unwrap();
    menu.frame();
    assert_eq!(menu.toggled("Show Grid"), None);
}

/// Every group heading in View › Smart Guides and View › Snapping starts after a separator, so it reads as the title of
/// the rows under it and not as one more row of the group above.
#[test]
fn the_headings_of_the_smart_guides_and_snapping_submenus_follow_a_separator() {
    let view = menu_nodes("View");
    for (submenu, wanted) in [("Smart Guides", "Angles"), ("Snapping", super::smart_guides::SCOPE_HEADING)] {
        let items = submenu_nodes(&view, submenu).unwrap_or_else(|| panic!("View › {submenu}"));
        let headings: Vec<(usize, &str)> =
            items.iter().enumerate().filter_map(|(i, n)| if let Node::Heading(title) = n { Some((i, title.as_str())) } else { None }).collect();
        assert!(headings.iter().any(|(_, title)| *title == wanted), "{submenu} has {wanted}: {headings:?}");
        let breaks = separators(items);
        for (i, title) in headings {
            assert!(i > 0 && breaks.contains(&(i - 1)), "{submenu}: a separator comes before {title}");
        }
    }
}

/// View › Smart Guides › Construction Guide Angles follows Construction Guides: it sets the angles that `prefs.get` and
/// the Preferences window read, checks the set in use, and is dimmed with a reason while Construction Guides is off. With
/// no parameters the command reads the set, and a refused call changes nothing.
#[test]
fn construction_guide_angles_sets_the_preference_and_checks_the_set_in_use() {
    let command = super::smart_guides::ANGLES;
    let view = menu_nodes("View");
    let items = submenu_nodes(&view, "Smart Guides").expect("View › Smart Guides");
    let guides = items.iter().position(|n| matches!(n, Node::Item(it) if it.command.id == "view.smartGuides.construction")).unwrap();
    assert!(matches!(&items[guides + 1], Node::Submenu { .. }), "the angles are right under Construction Guides");
    let angles = submenu_nodes(items, "Construction Guide Angles").expect("the angles submenu");
    let rows = command_rows(angles);
    assert!(rows.iter().all(|(_, id, _)| *id == command));

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.construction_guides = true;
    let undo = app.session.active().unwrap().history.undo.len();
    let shown = |app: &VectorcraftApp| -> Vec<String> {
        rows.iter().filter(|(_, id, p)| checked(app, id, p) == Some(true)).map(|(label, ..)| label.to_string()).collect()
    };
    assert_eq!(shown(&app), ["90° & 45° Angles"], "the default");
    assert_eq!(checked(&app, command, &json!({})), None, "no set named, nothing to check");

    assert_eq!(app.run(command, json!({"angles": "30° Angles"})).unwrap(), json!({"angles": "30° Angles"}));
    assert_eq!(app.run("prefs.get", json!({"key": "constructionAngles"})).unwrap(), json!("30° Angles"));
    assert_eq!(app.ui.engine_prefs["constructionAngles"], json!("30° Angles"), "the preferences to save hold it");
    assert_eq!(shown(&app), ["30° Angles"]);
    for bad in
        [json!({"angles": "35° Angles"}), json!({"angles": 30}), json!({"set": "90° Angles"}), json!({"angles": "90° Angles", "x": 1}), json!([])]
    {
        assert!(app.run(command, bad.clone()).is_err(), "{bad}");
        assert_eq!(app.run(command, json!({})).unwrap(), json!({"angles": "30° Angles"}), "{bad} changes nothing");
    }

    let (_, id, params) = rows[0];
    assert!(enabled(&app, id));
    app.run("view.smartGuides.construction", json!({})).unwrap();
    assert!(!app.session.prefs.construction_guides);
    assert_eq!(super::state::shown_state(&app, id, params), Some((false, Some(false))), "dimmed, and the check stays readable");
    assert_eq!(super::why_off(&app, id), Some(Some("turn on Construction Guides first".into())));
    // A shortcut of a dimmed row runs it too: it says why and changes nothing.
    for params in [params.clone(), json!({})] {
        app.ui.status.clear();
        invoke(&mut app, id, params.clone());
        assert!(app.ui.status.contains("turn on Construction Guides first"), "{params}: {}", app.ui.status);
        assert_eq!(app.session.prefs.construction_angles, "30° Angles", "{params}");
    }
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// The rotation steps' submenus in View › Smart Guides (#973) set the preferences the tools read and check the step in
/// use, each its own. The ticks' step is dimmed with a reason while Angle Ticks While Rotating is off, and Shift's never
/// is. With no parameters a command reads its step, and a refused call changes nothing.
#[test]
fn rotation_steps_set_their_preferences_and_check_the_step_in_use() {
    use super::smart_guides::{SHIFT_STEP, TICK_STEP};
    let view = menu_nodes("View");
    let items = submenu_nodes(&view, "Smart Guides").expect("View › Smart Guides");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.session.prefs.rotation_angle_ticks = true;
    let undo = app.session.active().unwrap().history.undo.len();
    for (command, label, key, default) in
        [(TICK_STEP, "Angle Tick Step", "rotationTickStep", "5°"), (SHIFT_STEP, "Shift Step While Rotating", "rotationShiftStep", "45°")]
    {
        let rows = command_rows(submenu_nodes(items, label).unwrap_or_else(|| panic!("no {label}")));
        assert_eq!(rows.len(), super::smart_guides::STEP_CHOICES.len() + 1, "{label}: the ready steps and the row that asks for another");
        let ready: Vec<f64> = rows.iter().filter_map(|(_, _, p)| p["angle"].as_f64()).collect();
        assert_eq!(ready, [1.0, 2.0, 3.0, 5.0, 10.0, 15.0, 20.0, 30.0, 45.0, 90.0], "{label}");
        assert!(rows.iter().all(|(_, id, _)| *id == command), "{label}");
        let shown = |app: &VectorcraftApp| -> Vec<String> {
            rows.iter().filter(|(_, id, p)| checked(app, id, p) == Some(true)).map(|(label, ..)| label.to_string()).collect()
        };
        assert_eq!(shown(&app), [default], "{label}: the default");
        assert_eq!(app.run(command, json!({"angle": 15})).unwrap(), json!({"angle": 15.0}));
        assert_eq!(app.run("prefs.get", json!({"key": key})).unwrap(), json!(15.0));
        assert_eq!(app.ui.engine_prefs[key], json!(15.0), "the preferences to save hold it");
        assert_eq!(shown(&app), ["15°"], "{label}");
        for bad in [json!({"angle": 0}), json!({"angle": 181}), json!({"angle": "15"}), json!({"step": 15}), json!({"angle": 5, "x": 1}), json!([])] {
            assert!(app.run(command, bad.clone()).is_err(), "{bad}");
            assert_eq!(app.run(command, json!({})).unwrap(), json!({"angle": 15.0}), "{bad} changes nothing");
        }
    }

    app.session.prefs.rotation_angle_ticks = false;
    let why = "turn on Angle Ticks While Rotating first";
    assert_eq!(super::why_off(&app, TICK_STEP), Some(Some(why.into())));
    assert!(enabled(&app, SHIFT_STEP), "Shift's step needs no ticks");
    // A shortcut of a dimmed row runs it too: it says why and changes nothing.
    for params in [json!({"angle": 30}), json!({})] {
        app.ui.status.clear();
        invoke(&mut app, TICK_STEP, params.clone());
        assert!(app.ui.status.contains(why), "{params}: {}", app.ui.status);
        assert_eq!(app.session.prefs.rotation_tick_step, 15.0, "{params}");
    }
    invoke(&mut app, SHIFT_STEP, json!({"angle": 30}));
    assert_eq!(app.session.prefs.rotation_shift_step, 30.0);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

/// While Smart Guides is off, a choice that needs them stays available and its row says why it has no effect; the other
/// choices, and every choice while Smart Guides is on, say nothing.
#[test]
fn a_choice_that_needs_smart_guides_says_so_while_they_are_off() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let mut row = |guides: bool, id: &str| {
        app.ui.view.smart_guides = guides;
        model::refresh(&mut app, &ctx);
        let item = app.menus.bar.items().into_iter().find(|it| it.command.id == id).unwrap_or_else(|| panic!("no {id}"));
        assert!(enabled(&app, id), "{id}");
        item.tooltip.clone()
    };
    let ticks = "view.smartGuides.rotationAngleTicks";
    assert_eq!(row(false, ticks).as_deref(), Some("Has no effect while Smart Guides is off."));
    assert_eq!(row(true, ticks), None);
    assert_eq!(row(false, "view.smartGuides.measurementLabels"), None);
    // Construction Guides is on by default, so the angles are available.
    assert_eq!(row(false, super::smart_guides::ANGLES).as_deref(), Some("Has no effect while Smart Guides is off."));
}
