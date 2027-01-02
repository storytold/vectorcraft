use std::collections::HashSet;

use craft::behavior::{IconId, Mixed};
use egui::{Key, Modifiers, vec2};
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use crate::menus::Node;
use crate::state::{CustomToolbar, UiState};
use crate::tests::panel_harness::Panel;
use crate::tests::picks::open_dialogs;

include!("../../tests/support/custom_toolbars/items/tests.rs");

const ALIGN_LEFT: &str = r#"object.align {"horizontal":"left"}"#;
const CMYK: &str = r#"file.documentColorMode {"mode":"cmyk"}"#;
const RGB: &str = r#"file.documentColorMode {"mode":"rgb"}"#;
const SETTINGS: &str = r#"edit.preferences {"category":"General"}"#;
/// The id Object › Group has if it is saved while it is not built.
const GROUP_BY_PATH: &str = "menu:Object › Group";

/// The commands of the toolbar called Mine, and the dialogs.
fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    footer(app, ui, 1);
}

/// [`draw`] in a rail of two columns.
fn draw_two(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    footer(app, ui, 2);
}

fn footer(app: &mut VectorcraftApp, ui: &mut egui::Ui, columns: usize) {
    if let Some(id) = app.ui.custom_toolbars.first().map(|bar| bar.id) {
        let looks = crate::custom_toolbars::command_looks(app, ui, id);
        crate::custom_toolbars::add_menu(app, ui, id, &looks, columns, false, None);
    }
    crate::tests::picks::dialogs(app, ui);
}

/// The toolbar called Mine with the buttons `ids`, in a window tall enough for its menus.
fn shown(ids: &[&str], draw: fn(&mut VectorcraftApp, &mut egui::Ui)) -> Panel {
    let mut app = app();
    for id in ids {
        app.run("toolbar.addCommand", json!({"command": id, "toolbar": "Mine"})).unwrap();
    }
    let mut panel = Panel::new(app, draw);
    panel.room(vec2(1200.0, 5000.0));
    panel.frame();
    panel
}

/// The left edges of the selected objects, smallest first.
fn lefts(app: &VectorcraftApp) -> Vec<f64> {
    let st = app.session.active().unwrap();
    let mut lefts: Vec<f64> = st.selection.objects.iter().filter_map(|id| Some(st.doc.node(*id)?.geometric_bounds()?.x0)).collect();
    lefts.sort_by(f64::total_cmp);
    lefts
}

/// The texts of the tooltip of the control named `name`.
fn tip(panel: &mut Panel, name: &str) -> String {
    panel.hover(name);
    panel.advance(2.0);
    panel.frame();
    panel.frame();
    panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n")
}

/// Add Menu Item shows the menu bar in its menus, and a click on Object › Align › Horizontal Align
/// Left adds that item, whose button aligns the selected objects as the menu item does.
#[test]
fn a_menu_item_with_params_of_its_own_is_added_from_the_menu_and_runs() {
    let mut panel = shown(&[], draw);
    panel.click("Add Tool…");
    for row in ["Add Menu Item", "Object", "Align", "Horizontal Align Left"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    assert_eq!(commands(&panel.app()), [ALIGN_LEFT]);
    panel.app().run("select.all", json!({})).unwrap();
    panel.frame();
    assert_eq!(lefts(&panel.app()), [10.0, 80.0]);
    panel.click("Horizontal Align Left");
    assert_eq!(lefts(&panel.app()), [10.0, 10.0], "the button ran the item");
}

/// With User Interface › Add Tool… Menu in Submenus off, Add Tool…'s menu lists the tools under their headings and has
/// no Add Tool submenu. On, as it is by default, Remove Tool and Remove Command come first, the tools move into an Add
/// Tool submenu above Add Command and Add Menu Item, which has a submenu for each heading, and a click on a tool there
/// adds it after the toolbar's tools.
#[test]
fn add_tool_submenus_moves_the_tools_into_a_submenu() {
    let with_wand = |app: &mut VectorcraftApp| app.run("toolbar.addTool", json!({"tool": "magicWand", "toolbar": "Mine"})).map(|_| ());
    let mut off = shown(&["object.group"], draw);
    with_wand(&mut off.app()).unwrap();
    off.app().run("prefs.set", json!({"key": "addToolSubmenus", "value": false})).unwrap();
    off.frame();
    off.click("Add Tool…");
    assert!(off.shows("Select:"), "off, the menu lists the tools under their headings");
    assert_eq!(off.count_named("Add Tool"), 0, "off, the menu has no Add Tool submenu");

    let mut on = shown(&["object.group"], draw);
    with_wand(&mut on.app()).unwrap();
    on.frame();
    on.click("Add Tool…");
    assert!(!on.shows("Select:"), "on, the menu itself lists no tool headings");
    let [tool, command, item] = ["Add Tool", "Add Command", "Add Menu Item"].map(|row| on.menu_item_center(row).y);
    assert!(tool < command && command < item, "Add Tool, Add Command, Add Menu Item: {tool} {command} {item}");
    let [tools, commands] = ["Remove Tool:", "Remove Command:"].map(|heading| on.rect(heading).center().y);
    assert!(tools < commands && commands < tool, "Remove Tool, then Remove Command, then the submenus: {tools} {commands} {tool}");
    on.click_menu_item("Add Tool");
    on.frame();
    for (heading, _) in crate::edit_toolbar::sections() {
        assert!(on.menu_item_enabled(heading), "Add Tool has a submenu for {heading}");
    }
    assert!(!on.shows("Lasso Tool"), "the tools are in the submenus of their headings");
    on.click_menu_item("Select");
    on.frame();
    assert!(on.menu_item_enabled("Lasso Tool"));
    // The tool is under Remove Tool too: its row in the submenu is level with Lasso Tool's column.
    let column = on.menu_item_center("Lasso Tool").x;
    let dimmed = on.rects("Magic Wand Tool").into_iter().find(|row| row.x_range().contains(column)).expect("the tool is under Select");
    on.click_at(dimmed.center());
    on.frame();
    assert_eq!(on.app().ui.custom_toolbars[0].slots, [["magicWand"]], "a click on its dimmed row under Select adds nothing");
    on.click_menu_item("Lasso Tool");
    on.frame();
    let slots = on.app().ui.custom_toolbars[0].slots.clone();
    assert_eq!(slots, [["magicWand"], ["lasso"]], "the click added the tool after the toolbar's tool");
}

/// Add Command's search finds the menu bar's items that are no results of the Command Palette too,
/// by their labels and their menus.
#[test]
fn add_command_finds_the_menu_bars_items() {
    let mut panel = shown(&[], |app, ui| {
        let found = crate::palette::command_matches(app, ui, "horizontal align left", 30);
        for (id, name) in found {
            craft::ui::contract::Show::show(craft::ui::display::Text::new(format!("{id}|{name}")), ui);
        }
    });
    panel.frame();
    let want = format!("{ALIGN_LEFT}|Object › Align › Horizontal Align Left");
    assert!(panel.texts().iter().any(|(text, _)| *text == want), "{:?}", panel.texts());
}

/// A button with an icon shows it in place of its label and keeps the label as its name; a label
/// given with Rename Button… shows in the icon's place, and a command with no icon shows its label.
#[test]
fn a_button_shows_its_commands_icon() {
    let mut panel = shown(&["object.group", "help.safeMode"], draw);
    assert!(icon("object.group", ToolIcons::Classic).is_some() && icon("help.safeMode", ToolIcons::Classic).is_none());
    assert!(panel.shows("Group") && panel.painted("Group").is_empty(), "Group shows its icon alone");
    assert_eq!(panel.painted("Safe Mode").len(), 1, "a command with no icon shows its label");
    panel.app().run("toolbar.renameCommand", json!({"command": "object.group", "toolbar": "Mine", "label": "Grp"})).unwrap();
    panel.frame();
    assert_eq!(panel.painted("Grp").len(), 1, "a label of its own shows");
}

#[test]
fn the_recent_files_button_shows_home_and_keeps_the_document_open() {
    let mut panel = shown(&["file.recentFiles"], draw);
    let recent = std::env::temp_dir().join("vectorcraft-toolbar-recent").join("Drawing.svg").to_string_lossy().into_owned();
    let uid = {
        let mut app = panel.app();
        app.ui.recent_files = vec![recent.clone()];
        assert_eq!(app.run("file.recentFiles", json!({})).unwrap(), json!([recent]));
        assert!(!menus::home_showing(&app));
        app.session.active().unwrap().uid
    };

    panel.click("Recent Files");
    let app = panel.app();
    assert!(menus::home_showing(&app));
    assert_eq!(app.session.active().unwrap().uid, uid);
}

/// Saved selection slots share one icon, so each button paints its slot number under it, on a line
/// of its own, and a click on one recalls that slot's selection.
#[test]
fn a_numbered_commands_button_shows_its_slot_number() {
    let mut panel = shown(&["select.recall1", "select.recall2", "object.group"], draw_two);
    panel.app().run("select.all", json!({})).unwrap();
    panel.app().run("select.save", json!({"name": "Both"})).unwrap();
    let first = panel.app().session.active().unwrap().selection.objects.first().copied().unwrap();
    panel.app().run("select.none", json!({})).unwrap();
    panel.app().run("select.add", json!({"ids": [first.0]})).unwrap();
    panel.app().run("select.save", json!({"name": "One"})).unwrap();
    panel.app().run("select.none", json!({})).unwrap();
    panel.frame();
    assert_eq!(panel.painted("1").len(), 1, "Saved Selection 1 shows its number");
    assert_eq!(panel.painted("2").len(), 1, "Saved Selection 2 shows its number");
    let (one, two) = (panel.painted("1")[0], panel.painted("2")[0]);
    assert!(two.top() >= one.bottom(), "each slot takes a line of its own in a rail of two columns");
    assert!(panel.rect("Group").top() >= two.bottom(), "an icon after a slot does not share its line");
    panel.click_at(two.center());
    let picked = panel.app().session.active().unwrap().selection.objects.to_vec();
    assert_eq!(picked, [first], "the second slot's button recalls the second saved selection");
}

/// In a rail of two columns two icons that follow each other share a line; in one column each has
/// its own.
#[test]
fn icons_share_a_line_in_a_rail_of_two_columns() {
    let tops = |draw| {
        let panel = shown(&["object.group", "object.ungroup", "object.lock"], draw);
        ["Group", "Ungroup", "Selection"].map(|name| panel.rect(name).top())
    };
    let [group, ungroup, lock] = tops(draw);
    assert!(group < ungroup && ungroup < lock, "one column: {group} {ungroup} {lock}");
    let [group, ungroup, lock] = tops(draw_two);
    assert!(group == ungroup && ungroup < lock, "two columns: {group} {ungroup} {lock}");
}

/// A button is dimmed while its menu item is, its tooltip says why, and a click runs nothing.
#[test]
fn a_dimmed_button_says_why() {
    let mut panel = shown(&[ALIGN_LEFT], draw);
    assert!(!panel.enabled("Horizontal Align Left"), "nothing is selected");
    let why = {
        let app = panel.app();
        let item = menu_bar_items().find(ALIGN_LEFT).cloned().unwrap();
        crate::menus::model::off_reason(&app, &item.command, &item.label)
    };
    let shown = tip(&mut panel, "Horizontal Align Left");
    assert!(shown.contains("Object › Align › Horizontal Align Left") && shown.contains(&why), "{why}: {shown}");
    panel.app().run("select.all", json!({})).unwrap();
    panel.frame();
    assert!(panel.enabled("Horizontal Align Left"));
}

/// A button's tooltip shows its command's shortcut once.
#[test]
fn a_tooltip_shows_the_shortcut_once() {
    let mut panel = shown(&["object.group"], draw);
    let keys = crate::menus::shortcut_of(&panel.app(), "object.group").expect("Group's shortcut").display(crate::keymap::platform());
    let shown = tip(&mut panel, "Group");
    assert_eq!(shown.matches(&keys).count(), 1, "{keys}: {shown}");
}

/// A button whose menu item is checked is pressed, and follows the item as it changes.
#[test]
fn a_button_is_pressed_while_its_menu_item_is_checked() {
    let mut panel = shown(&[CMYK, RGB], draw);
    let pressed = |panel: &Panel| ["CMYK Color", "RGB Color"].map(|name| panel.toggled(name));
    let (on, off) = (Some(Mixed::Same(true)), Some(Mixed::Same(false)));
    panel.app().run("file.documentColorMode", json!({"mode": "rgb"})).unwrap();
    panel.frame();
    assert_eq!(pressed(&panel), [off, on]);
    panel.click("CMYK Color");
    assert_eq!(pressed(&panel), [on, off], "the button ran its item");
}

/// A click on Snapping Preset opens the presets View › Snapping › Presets lists, with the one in use checked and Custom
/// dimmed, and a click on one turns its switches on. The button does so with its icon and with a label of its own.
#[test]
fn the_snapping_preset_button_lists_the_presets() {
    const BUTTON: &str = "Snapping Preset";
    let mut panel = shown(&["view.snappingPreset"], draw);
    let in_use = |panel: &Panel| panel.app().run("view.snappingPreset", json!({})).unwrap()["preset"].clone();
    let checked = |panel: &Panel| ["Default", "Grid", "Pixel", "Glyph", "Custom"].map(|name| panel.toggled(name) == Some(Mixed::Same(true)));
    assert_eq!(in_use(&panel), "default");
    assert!(!panel.shows("Grid"), "the list is closed");

    panel.click(BUTTON);
    panel.frame();
    assert_eq!(checked(&panel), [true, false, false, false, false]);
    assert!(panel.menu_item_enabled("Grid") && !panel.menu_item_enabled("Custom"));
    panel.click_menu_item("Grid");
    assert_eq!(in_use(&panel), "grid");
    let view = panel.app().ui.view.clone();
    assert!(view.snap_to_grid && !view.smart_guides);
    panel.frame();
    assert!(!panel.shows("Grid"), "a pick closes the list");

    panel.app().run("toolbar.renameCommand", json!({"command": "view.snappingPreset", "toolbar": "Mine", "label": "Snap"})).unwrap();
    panel.app().run("view.snapToPixel", json!({})).unwrap();
    assert_eq!(in_use(&panel), "custom", "Grid with Snap to Pixel on is no preset");
    panel.frame();
    panel.click("Snap, Snapping Preset");
    panel.frame();
    assert_eq!(checked(&panel), [false, false, false, false, true]);
    panel.click_menu_item("Pixel");
    assert_eq!(in_use(&panel), "pixel");
    assert!(open_dialogs(&panel.app()).is_empty());
}

/// The button of a Window menu panel hides a docked panel and shows it again, as its menu item does.
#[test]
fn a_panel_button_hides_the_panel_it_shows() {
    let mut panel = shown(&["panel:layers"], draw);
    let visible = |panel: &Panel, id| crate::panel_docking::visible(&panel.app(), id);
    panel.app().run("window.collapseDock", json!({"collapsed": false})).unwrap();
    panel.app().run("window.panel.dock", json!({"panel": "layers", "side": "End"})).unwrap();
    panel.app().run("window.panel.dock", json!({"panel": "links", "onto": "layers"})).unwrap();
    panel.app().run("window.panel.activate", json!({"panel": "layers"})).unwrap();
    panel.frame();
    assert!(visible(&panel, "layers"));
    assert_eq!(panel.toggled("Layers"), Some(Mixed::Same(true)));
    panel.click("Layers");
    assert!(!visible(&panel, "layers"), "the first click hides Layers");
    assert!(visible(&panel, "links"), "the neighboring tab stays open");
    panel.click("Layers");
    assert!(visible(&panel, "layers"), "the second click shows Layers");
}

/// The hover text of a panel's button lists every shortcut of the panel, once.
#[test]
fn a_panel_buttons_hover_text_lists_every_shortcut() {
    let keys = ["Cmd+Alt+Shift+F1", "Cmd+Alt+Shift+F2"];
    let mut overrides = craft::keymap::Overrides::new();
    assert!(overrides.insert(crate::keymap::stored_key("panel:layers"), keys.map(str::to_owned).to_vec()));
    let mut panel = shown(&["panel:layers"], draw);
    panel.app().ui.shortcut_sets.save_as("Mine", overrides, &crate::shortcut_editor::BUILTINS).unwrap();
    crate::shortcut_editor::use_active_set(&mut panel.app());
    panel.frame();
    panel.frame();
    panel.hover("Layers");
    panel.advance(craft::ui::contract::tooltip::DELAY);
    panel.frame();
    panel.frame();
    let written = keys.map(|key| Chord::parse(key).unwrap().display(crate::keymap::platform()));
    let tip = format!("Window › Layers ({})", written.join(", "));
    assert_eq!(panel.painted(&tip).len(), 1, "{tip} in {:?}", panel.texts());
}

/// The button of a "…" item with params of its own opens the dialog its menu item opens, and is
/// dimmed while that item is.
#[test]
fn a_dialog_items_button_opens_its_dialog() {
    let item = menu_bar_items().items.iter().find(|item| item.label == "1 Color Job…").cloned().unwrap();
    let mut panel = shown(&[&item.id], draw);
    assert!(!panel.enabled("1 Color Job"), "nothing is selected");
    panel.app().run("select.all", json!({})).unwrap();
    panel.frame();
    assert!(open_dialogs(&panel.app()).is_empty());
    let mut by_menu = app();
    by_menu.run("select.all", json!({})).unwrap();
    let (id, params) = menus::click_target(&item.label, &item.command.id, &item.command.params);
    assert_eq!(item.run(), CommandRef::with_params(id.clone(), params.clone()));
    menus::invoke(&mut by_menu, &id, params);
    panel.click("1 Color Job");
    panel.frame();
    assert_eq!(open_dialogs(&by_menu).len(), 1, "the menu item opens one");
    assert_eq!(open_dialogs(&panel.app()).len(), 1, "and so does the button");
}

/// Two items that are not built yet.
fn unbuilt() -> MenuBarItems {
    let light = menus::sub("Light", vec![menus::todo("Glow Later…"), menus::todo("Shine Later…")]);
    MenuBarItems::of(vec![("Effect", vec![light])], Target::Linux)
}

/// The buttons of the [`unbuilt`] items, the second with an icon.
fn draw_unbuilt(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    for (item, icon) in unbuilt().items.iter().zip([None, Some("lock")]) {
        let look = crate::custom_toolbars::CommandLook { id: item.id.clone(), text: Some(item.text(Lang::EN)), own: None, icon, slot: None };
        crate::custom_toolbars::command_button(app, ui, "Mine", &look, (0, 1), false);
    }
}

#[test]
fn custom_toolbar_command_buttons_count_toward_its_resizable_grid() {
    let mut app = app();
    let id = app.ui.custom_toolbars[0].id;
    let owner = crate::toolbar::Owner::Toolbar(id);
    let before = crate::toolbar::dock_grid(&app, &owner).most;
    app.run("toolbar.addCommand", json!({"command": "object.group", "toolbar": "Mine"})).unwrap();
    app.run("toolbar.addCommand", json!({"command": "object.ungroup", "toolbar": "Mine"})).unwrap();
    assert_eq!(crate::toolbar::dock_grid(&app, &owner).most, before + 2);
}

#[test]
fn text_command_button_containment_follows_the_toolbar_width() {
    const LABEL: &str = "Add Inscribed Circle";
    for (width, complete) in [(70.0, false), (220.0, true)] {
        let mut panel = Panel::showing(app(), move |app, ui| {
            let item = menus::sub("Path", vec![menus::todo(LABEL)]);
            let items = MenuBarItems::of(vec![("Object", vec![item])], Target::Linux);
            let item = &items.items[0];
            let look =
                crate::custom_toolbars::CommandLook { id: item.id.clone(), text: Some(item.text(Lang::EN)), own: None, icon: None, slot: None };
            ui.scope(|ui| {
                ui.set_width(width);
                crate::custom_toolbars::command_button(app, ui, "Mine", &look, (0, 1), false);
            });
        });
        panel.frame();
        let rect = panel.rect_role(LABEL, craft::ui::contract::Role::BUTTON);
        assert!(rect.width() <= width + 0.5, "the text button stays inside the toolbar: {rect:?}, {width}");
        if complete {
            assert!(
                panel.painted_runs(LABEL).iter().any(|(run, clip, elided)| !elided && clip.contains_rect(*run)),
                "the wider toolbar shows the complete label"
            );
        } else {
            assert!(panel.elided(LABEL), "the narrow toolbar shortens the label with an ellipsis");
        }
    }
}

/// An item that is not built yet can be held under an id of its own: its button is dimmed, says so,
/// and runs nothing.
#[test]
fn an_item_that_is_not_built_yet_is_a_dimmed_button() {
    let items = unbuilt();
    let ids: Vec<&str> = items.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["menu:Effect › Light › Glow Later…", "menu:Effect › Light › Shine Later…"]);
    for (id, item) in ids.iter().zip(&items.items) {
        assert_eq!(items.find(id).map(|found| &found.label), Some(&item.label));
        assert!(!item.built());
    }
    let names = ["Glow Later", "Shine Later"];
    let mut panel = shown(&[], draw_unbuilt);
    let runs = panel.app().run_count;
    for name in names {
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(panel.focused(name), "Tab focuses {name}");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(panel.app().run_count, runs, "Enter on {name} runs nothing");
    }
    for name in names {
        let mut panel = shown(&[], draw_unbuilt);
        assert!(!panel.enabled(name));
        let runs = panel.app().run_count;
        panel.click(name);
        assert_eq!(panel.app().run_count, runs, "a click on {name} runs nothing");
        let shown = tip(&mut panel, name);
        assert!(shown.contains(&format!("Effect › Light › {name}…")), "{shown}");
        assert_eq!(shown.matches(crate::menus::model::TODO_TOOLTIP).count(), 1, "{shown}");
    }
}

/// A button saved while its item was not built is the item's, with its label, once its place in the
/// menus holds a built one: the toolbar holds the item once, by either id.
#[test]
fn a_button_saved_before_its_item_was_built_is_the_items() {
    let mut app = app();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let bar = json!({"id": 1, "name": "Mine", "slots": [["pen"]], "commands": ["object.lock", GROUP_BY_PATH, "object.group"], "labels": {GROUP_BY_PATH: "Grp"}});
    saved["custom_toolbars"] = json!([bar]);
    *app.ui = serde_json::from_value::<UiState>(saved).unwrap().sanitized();
    assert_eq!(commands(&app), ["object.lock", "object.group"]);
    assert_eq!(app.ui.custom_toolbars[0].labels["object.group"], "Grp");
    let mut run = |id: &str, p: Value| app.run(id, p);
    let added = run("toolbar.addCommand", json!({"command": GROUP_BY_PATH, "toolbar": "Mine", "at": 0})).unwrap();
    assert_eq!(added, json!(["object.group", "object.lock"]), "it moves");
    run("toolbar.renameCommand", json!({"command": GROUP_BY_PATH, "toolbar": "Mine", "label": "G"})).unwrap();
    assert!(run("toolbar.addCommand", json!({"command": "menu:Object › No Such Item", "toolbar": "Mine"})).is_err());
    let left = run("toolbar.removeCommand", json!({"command": GROUP_BY_PATH, "toolbar": "Mine"})).unwrap();
    assert_eq!(left, json!(["object.lock"]));
}

/// The menu path of a Window menu item names the item's button by its place in either layout of the menu, whichever
/// one is on.
#[test]
fn a_window_menu_path_of_either_layout_names_the_items_button() {
    let mut app = app();
    for one_list in [false, true] {
        app.session.prefs.window_panels_in_one_list = one_list;
        for path in ["menu:Window › Document Bar", "menu:Window › Toolbars › Document Bar"] {
            let added = app.run("toolbar.addCommand", json!({"command": path, "toolbar": "Mine"})).unwrap();
            assert_eq!(added, json!(["window.documentBar"]), "{path} {one_list}");
            app.run("toolbar.removeCommand", json!({"command": path, "toolbar": "Mine"})).unwrap();
        }
    }
}

/// Add Command's results and a button's name give the place of a panel and of a bar in the layout of the Window menu that
/// is on. The label stays, and so does the name of a command of another menu.
#[test]
fn panels_and_bars_are_named_by_their_place_in_the_current_layout() {
    crate::i18n::set_current(Lang::EN);
    let mut app = app();
    let ctx = crate::testing::ui_context();
    for (one_list, guide, bar) in
        [(false, "Window › Color Tools › Color Guide", "Window › Toolbars › Document Bar"), (true, "Window › Color Guide", "Window › Document Bar")]
    {
        app.session.prefs.window_panels_in_one_list = one_list;
        for (id, query, name) in
            [("panel:colorGuide", "color guide", guide), ("window.documentBar", "document bar", bar), ("object.group", "group", "Object › Group")]
        {
            let mut found = vec![];
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| found = palette::command_matches(&mut app, ui, query, 40));
            out.textures_delta.clear();
            let shown = found.iter().find(|(key, _)| key == id).map(|(_, name)| name.as_str());
            assert_eq!(shown, Some(name), "{id}, one list: {one_list}");
        }
        let listed = |name: &str| ButtonText { label: "Color Guide".into(), name: name.into(), command: CommandRef::new("window.panel") };
        let text = button_text("panel:colorGuide", Some(listed("Window › Show Panel › Color Guide")), one_list).unwrap();
        let toggles = CommandRef::with_params("window.panel", json!({"panel": "colorGuide", "toggle": true}));
        assert_eq!(text, ButtonText { command: toggles, ..listed(guide) });
    }
}

#[test]
fn a_brush_library_item_keeps_its_id_and_search_shows_its_current_path() {
    crate::i18n::set_current(Lang::EN);
    let grouped = menu_bar_items_with_panels(false);
    let one_list = menu_bar_items_with_panels(true);
    let command = CommandRef::with_params("window.brushLibrary", json!({"library": "arrows"}));
    let grouped_item = grouped.items.iter().find(|item| item.command == command).expect("Arrows in the grouped menu");
    let one_list_item = one_list.items.iter().find(|item| item.command == command).expect("Arrows in the one-list menu");
    assert_eq!(grouped_item.id, one_list_item.id);

    for (one_list, item, path) in
        [(false, grouped_item, &["Window", "Artwork Libraries", "Brush Libraries"][..]), (true, one_list_item, &["Window", "Brush Libraries"][..])]
    {
        assert_eq!(item.path.as_slice(), path);
        let entries = search_entries(Lang::EN, one_list);
        let entry = entries.iter().find(|entry| entry.ids().contains(&item.id)).expect("Arrows in Add Command search");
        assert_eq!(entry.path().iter().map(|part| part.as_str()).collect::<Vec<_>>(), path);
    }
}

/// A saved button for an export or a library save that writes no file without a path loads as the
/// button that opens its dialog, with its label, and once when the toolbar holds both. A click on
/// the one for Export Cut File opens the Cut dialog.
#[test]
fn a_saved_export_without_a_path_loads_as_its_dialogs_button() {
    let moved = [
        ("cut.export", "ui.cutDialog"),
        ("document.exportForScreens", "file.exportForScreens"),
        ("swatch.library.save", "ui.saveSwatchLibrary"),
        ("graphicStyle.saveLibrary", "ui.saveGraphicStyleLibrary"),
        ("brush.saveLibrary", "ui.saveBrushLibrary"),
        ("symbol.saveLibrary", "ui.saveSymbolLibrary"),
    ];
    let mut app = app();
    let saved = serde_json::to_value(&app.ui).unwrap();
    let load = |commands: &[&str], labels: Value| {
        let mut saved = saved.clone();
        saved["custom_toolbars"] = json!([{"id": 1, "name": "Mine", "slots": [["pen"]], "commands": commands, "labels": labels}]);
        serde_json::from_value::<UiState>(saved).unwrap().sanitized()
    };
    for (old, dialog) in moved {
        assert!(!can_hold(old) && can_hold(dialog), "{old}");
        *app.ui = load(&["object.lock", old, "object.group"], json!({(old): "Mine"}));
        assert_eq!(commands(&app), ["object.lock", dialog, "object.group"]);
        assert_eq!(app.ui.custom_toolbars[0].labels, [(dialog.to_string(), "Mine".to_string())].into());
        *app.ui = load(&[dialog, old], json!({(old): "Old", (dialog): "New"}));
        assert_eq!(commands(&app), [dialog], "{old} is there once");
        assert_eq!(app.ui.custom_toolbars[0].labels[dialog], "New");
        *app.ui = load(&[dialog, old], json!({(old): "Old", (dialog): " "}));
        assert_eq!(app.ui.custom_toolbars[0].labels[dialog], "Old", "an empty label does not keep it out");
        *app.ui = load(&[old], json!({(old): "Old", (dialog): "Stray"}));
        assert_eq!(app.ui.custom_toolbars[0].labels[dialog], "Old", "nor does the label of no button");
    }
    *app.ui = load(&["cut.export"], json!({}));
    let mut panel = Panel::new(app, draw);
    panel.room(vec2(1200.0, 5000.0));
    panel.frame();
    assert!(panel.enabled("Cut"));
    panel.click("Cut");
    panel.frame();
    let open: Vec<_> = open_dialogs(&panel.app()).into_iter().map(|d| d.key).collect();
    assert_eq!(open, [Some(crate::dialogs::cut::KIND.to_string())]);
}

/// Every item is held, under its own id, by its command's id and its params too.
#[test]
fn a_command_with_its_items_params_is_the_item() {
    let mut app = app();
    let item = menu_bar_items().items.iter().find(|item| item.label == "Clean Up…").cloned().unwrap();
    assert!(!item.command.params.is_null() && item.id == "object.path.cleanUp");
    let spaced = item.command.key().replace(':', ": ");
    for command in [item.command.key(), spaced] {
        let added = app.run("toolbar.addCommand", json!({"command": command, "toolbar": "Mine"})).unwrap();
        assert_eq!(added, json!(["object.path.cleanUp"]), "{command}");
    }
    let all = menu_bar_items();
    for item in &all.items {
        let found = all.find(&item.command.key()).map(|found| found.run());
        assert!(found.is_none_or(|run| run == item.run()), "{}", item.id);
    }
}

/// Add Menu Item's rows are those of the platform's menu bar, and every item is found whatever the
/// platform.
#[test]
fn the_rows_are_the_platforms() {
    for (target, mac) in [(Target::Mac, true), (Target::Windows, false), (Target::Linux, false), (Target::Web, false)] {
        let items = MenuBarItems::of(menus::menu_tree(), target);
        let titles: Vec<&str> = items.rows.iter().map(|row| if let Row::Menu(title, _) = row { title.as_str() } else { "" }).collect();
        assert_eq!(titles.contains(&"VectorCraft"), mac, "{target:?}: {titles:?}");
        assert!(titles.contains(&"Object"), "{target:?}: {titles:?}");
        let Some(Row::Menu(_, file)) = items.rows.iter().find(|row| matches!(row, Row::Menu(title, _) if title == "File")) else {
            panic!("{target:?}: no File menu");
        };
        let exit = file.iter().any(|row| matches!(row, Row::Item(_, label) if label == "Exit"));
        assert_eq!(exit, target == Target::Windows, "{target:?}: only Windows has File › Exit");
        assert!(items.find(SETTINGS).is_some() && items.find("edit.preferences").is_some(), "{target:?}");
    }
}

/// The groups of rows between the dividers of each menu and submenu, by its path. A heading's text starts with `#`.
type Groups = Vec<(String, Vec<Vec<String>>)>;

/// Adds the groups of the menu bar's rows `nodes` at `path` to `out`, without the items that are not in `held` and the
/// groups that hold none. Returns whether the menu holds one.
fn bar_groups(nodes: &[Node], held: &HashMap<String, usize>, path: &str, out: &mut Groups) -> bool {
    let mut groups = Vec::new();
    for group in nodes.split(|node| matches!(node, Node::Separator)) {
        let mut names = Vec::new();
        let mut heading = None;
        for node in group {
            let name = match node {
                Node::Item(item) if held.contains_key(&item.command.key()) => item.label.clone(),
                Node::Submenu { label, children, .. } if bar_groups(children, held, &format!("{path} › {label}"), out) => label.clone(),
                Node::Heading(label) => {
                    heading = Some(format!("#{label}"));
                    continue;
                }
                _ => continue,
            };
            names.extend(heading.take());
            names.push(name);
        }
        if !names.is_empty() {
            groups.push(names);
        }
    }
    let holds = !groups.is_empty();
    if holds {
        out.push((path.to_string(), groups));
    }
    holds
}

/// Adds the groups of Add Menu Item's rows `rows` at `path` to `out`: a group with no row stands for a divider that is
/// first, last or next to another.
fn shown_groups(rows: &[Row], path: &str, out: &mut Groups) {
    let mut groups = vec![Vec::new()];
    for row in rows {
        let name = match row {
            Row::Item(_, label) => label.clone(),
            Row::Menu(title, inner) => {
                shown_groups(inner, &format!("{path} › {title}"), out);
                title.clone()
            }
            Row::Heading(label) => format!("#{label}"),
            Row::Divider => {
                groups.push(Vec::new());
                continue;
            }
        };
        groups.last_mut().expect("a group").push(name);
    }
    out.push((path.to_string(), groups));
}

/// Every menu and submenu of Add Menu Item has the groups of the platform's menu bar, in its order and under its
/// headings, with a divider between two groups and none before the first or after the last.
#[test]
fn the_rows_keep_the_groups_of_the_menu_bar() {
    for target in [Target::Mac, Target::Windows, Target::Linux, Target::Web] {
        let items = MenuBarItems::of(menus::menu_tree(), target);
        let menus = menus::menu_tree().into_iter().map(|(title, nodes)| Menu::new(title, nodes).role(menus::model::role(title))).collect();
        let mut expected = Groups::new();
        for menu in layout(&MenuBar::new(menus), target, &LayoutOptions::new(menus::model::APP_NAME)).bar.menus {
            bar_groups(&menu.children, &items.by_command, &menu.title, &mut expected);
        }
        let mut shown = Groups::new();
        for row in &items.rows {
            let Row::Menu(title, inner) = row else { panic!("{target:?}: {row:?} is not a menu") };
            shown_groups(inner, title, &mut shown);
        }
        assert_eq!(shown, expected, "{target:?}");
        let groups_of = |path: &str| shown.iter().find(|(at, _)| at == path).map(|(_, groups)| groups.as_slice()).unwrap_or_default();
        let arrange = groups_of("Object › Arrange");
        assert_eq!(arrange.last(), Some(&vec!["Send to Current Layer".to_string()]), "{target:?}: {arrange:?}");
        assert_eq!(arrange.len(), 2, "{target:?}: {arrange:?}");
        let effects = groups_of("Effect");
        assert!(effects.iter().any(|group| group[0] == "#Vector Effects"), "{target:?}: {effects:?}");
    }
}

/// A divider or heading that has lost its entries goes: at either end, beside another divider, and above an empty group.
#[test]
fn dividers_and_headings_stay_only_with_entries() {
    let part = |row: &&str| match *row {
        "-" => Part::Divider,
        heading if heading.starts_with('#') => Part::Heading,
        _ => Part::Entry,
    };
    let cases: [(&[&str], &[&str]); _] = [
        (&[], &[]),
        (&["-", "#x", "-"], &[]),
        (&["-", "a", "-", "-", "b", "-"], &["a", "-", "b"]),
        (&["#x", "-", "a"], &["a"]),
        (&["a", "-", "#x", "b", "#y"], &["a", "-", "#x", "b"]),
        (&["a", "-", "#x", "-", "b"], &["a", "-", "b"]),
        (&["a", "#x", "b"], &["a", "#x", "b"]),
        (&["#x", "#y", "b"], &["#y", "b"]),
    ];
    for (rows, kept) in cases {
        assert_eq!(grouped(rows.to_vec(), part), kept, "{rows:?}");
    }
}

/// A submenu with no toolbar items is left out with its divider. A Scripts subfolder keeps its name, divider, and heading.
#[test]
fn a_submenu_with_only_dividers_is_left_out_and_a_script_folder_keeps_its_name() {
    let script = |name: &'static str| menus::cp(name, crate::scripts_menu::COMMAND, json!({"script": format!("Layers/{name}.jsx")}));
    let object = vec![
        menus::c("Group", "object.group"),
        Node::Separator,
        menus::sub("Lists", vec![menus::placeholder("None"), Node::Separator, menus::placeholder("Nothing")]),
        Node::Separator,
        menus::sub("Layers", vec![script("one"), Node::Separator, menus::heading("Layer Scripts"), script("two")]),
    ];
    let items = MenuBarItems::of(vec![("Object", object)], Target::Linux);
    let rows = items.rows.iter().find_map(|row| match row {
        Row::Menu(title, rows) if title == "Object" => Some(rows.as_slice()),
        _ => None,
    });
    let Some([Row::Item(_, group), Row::Divider, Row::Menu(folder, scripts)]) = rows else { panic!("{rows:?}") };
    assert_eq!((group.as_str(), folder.as_str()), ("Group", "Layers"));
    assert!(
        matches!(scripts.as_slice(), [Row::Item(..), Row::Divider, Row::Heading(label), Row::Item(..)] if label == "Layer Scripts"),
        "{scripts:?}"
    );
    let german = Lang::all().find(|lang| lang.code() == "de").expect("German");
    assert_ne!(crate::i18n::tr(german, "Layers"), "Layers");
    assert_eq!(items.shown_title(folder, scripts, german), "Layers");
}

/// The open Add Menu Item menu draws its dividers: the rows on both sides of one are farther apart than two rows of a
/// group.
#[test]
fn add_menu_item_draws_the_dividers() {
    let mut panel = shown(&[], draw);
    panel.click("Add Tool…");
    for row in ["Add Menu Item", "Object", "Align"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    let rows = ["Vertical Align Center", "Vertical Align Bottom", "Align to Selection", "Align to Key Object"];
    let [center, bottom, selection, key] = rows.map(|row| panel.menu_item_center(row).y);
    assert!(selection - bottom > bottom - center + 1.0, "a divider is between the groups: {center} {bottom} {selection}");
    assert!((key - selection - (bottom - center)).abs() < 1.0, "none is inside a group: {center} {bottom} {selection} {key}");
}

/// The Effect menu in Add Menu Item has the menu bar's Vector Effects heading over the effects, as a heading and not a
/// row to click.
#[test]
fn add_menu_item_draws_the_headings() {
    let mut panel = shown(&[], draw);
    panel.click("Add Tool…");
    for row in ["Add Menu Item", "Effect"] {
        panel.click_menu_item(row);
        panel.frame();
    }
    let heading = panel.rect_role("Vector Effects", craft::ui::contract::Role::HEADING);
    let above = panel.menu_item_center("Document Raster Effects Settings…").y;
    let below = panel.menu_item_center("Color Adjustments").y;
    assert!(above < heading.center().y && heading.center().y < below, "{above} {heading:?} {below}");
}

/// The button of Settings' first page shows the shortcut its menu item shows.
#[test]
fn a_settings_page_shows_the_preferences_shortcut() {
    let mut panel = shown(&[SETTINGS], draw);
    let keys = crate::menus::shortcut_of(&panel.app(), "edit.preferences").expect("Preferences' shortcut").display(crate::keymap::platform());
    let shown = tip(&mut panel, "General");
    assert_eq!(shown.matches(&keys).count(), 1, "{keys}: {shown}");
}

#[test]
fn a_settings_page_button_opens_preferences_on_that_page() {
    let mut panel = shown(&[r#"edit.preferences {"category":"Units"}"#], draw);
    panel.click("Units");
    panel.frame();
    let app = panel.app();
    assert_eq!(crate::prefs_dialog::page(&app), Some("Units"));
    assert!(open_dialogs(&app).is_empty());
}

/// A toolbar's menu items are saved with it and load again, a toolbar saved before them loads
/// unchanged, and an id nothing has stays, dimmed, with the rest.
#[test]
fn menu_items_are_saved_with_their_toolbar() {
    let mut app = app();
    for id in ["object.group", ALIGN_LEFT, "panel:layers"] {
        app.run("toolbar.addCommand", json!({"command": id, "toolbar": "Mine"})).unwrap();
    }
    let load = |ui: &Value| serde_json::from_value::<UiState>(ui.clone()).unwrap().sanitized();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    assert_eq!(load(&saved).custom_toolbars, app.ui.custom_toolbars);
    let old = json!({"id": 1, "name": "Mine", "slots": [["pen", "curvature"]]});
    saved["custom_toolbars"] = json!([old]);
    let loaded = load(&saved).custom_toolbars;
    let bar: CustomToolbar = serde_json::from_value(old).unwrap();
    assert_eq!(loaded, [bar], "a toolbar of tools alone");
    let mixed = ["object.group", "no.such", r#"object.align {"horizontal":"sideways"}"#, "menu:Nowhere › Nothing", ALIGN_LEFT];
    saved["custom_toolbars"] = json!([{"id": 1, "name": "Mine", "slots": [["pen"]], "commands": mixed}]);
    *app.ui = load(&saved);
    assert_eq!(commands(&app), mixed);
    let mut panel = Panel::new(app, draw);
    panel.room(vec2(1200.0, 5000.0));
    panel.app().run("select.all", json!({})).unwrap();
    panel.frame();
    for gone in &mixed[1..4] {
        assert!(!panel.enabled(gone), "{gone} is dimmed");
    }
    assert!(panel.enabled("Group") && panel.enabled("Horizontal Align Left"));
}

/// A saved button whose click did nothing does not load as it was: a query's and the one for the
/// read-only Custom row of the snapping presets go, with their labels, and one for a setting that a
/// click gives no value loads as the button of the panel, drawer or dialog that has the setting. No
/// toolbar takes one again; the preset rows that run stay on offer.
#[test]
fn a_saved_button_that_did_nothing_goes_or_opens_its_settings() {
    const CUSTOM: &str = r#"view.snappingPreset {"preset":"custom"}"#;
    let mut app = app();
    let mut saved = serde_json::to_value(&app.ui).unwrap();
    let dropped = ["learn.list", "print.printerOptions", CUSTOM];
    let moved = [
        ("window.workspace.setOptions", "window.workspace.options"),
        ("toolbar.show", "window.editToolbar"),
        ("ui.layersFilter", "panel:layers"),
        ("ui.colorPanel", "panel:color"),
        ("ui.colorWheel", "panel:colorWheel"),
        ("retype.preview", "panel:retype"),
    ];
    let held: Vec<&str> = dropped.into_iter().chain(moved.map(|(old, _)| old)).chain(["object.group"]).collect();
    let labels = json!({"learn.list": "Lessons", "ui.colorPanel": "Mode"});
    saved["custom_toolbars"] = json!([{"id": 1, "name": "Mine", "slots": [["pen"]], "commands": held, "labels": labels}]);
    *app.ui = serde_json::from_value::<UiState>(saved).unwrap().sanitized();
    let now: Vec<&str> = moved.into_iter().map(|(_, now)| now).chain(["object.group"]).collect();
    assert_eq!(commands(&app), now);
    assert_eq!(app.ui.custom_toolbars[0].labels, [("panel:color".to_string(), "Mode".to_string())].into());
    for id in dropped.into_iter().chain(moved.map(|(old, _)| old)) {
        assert!(app.run("toolbar.addCommand", json!({"command": id, "toolbar": "Mine"})).is_err(), "{id}");
    }
    assert_eq!(commands(&app), now, "a refused button changes nothing");
    assert!(can_hold(r#"view.snappingPreset {"preset":"grid"}"#));
}

/// A click on a Playback Options button opens the dialog.
#[test]
fn a_playback_options_button_opens_its_dialog() {
    let mut panel = shown(&[crate::panels::actions::PLAYBACK_OPTIONS], draw);
    assert!(open_dialogs(&panel.app()).is_empty());
    panel.click("Playback Options");
    panel.frame();
    let open: Vec<_> = open_dialogs(&panel.app()).into_iter().map(|d| d.key).collect();
    assert_eq!(open, [Some("actionPlayback".to_string())]);
}

/// Every item a toolbar can hold has a button with a label, and items that share an id run the same
/// command.
#[test]
fn every_menu_item_has_a_button() {
    let all = menu_bar_items();
    assert!(all.items.len() > 400, "{}", all.items.len());
    for item in &all.items {
        assert!(can_hold(&item.id), "{}", item.id);
        let first = all.find(&item.id).unwrap();
        assert_eq!(first.run(), item.run(), "{}", item.id);
    }
    let names: HashSet<String> = all.items.iter().map(|item| item.text(Lang::EN).name).collect();
    assert_eq!(names.len(), all.items.len(), "each place in the menus has a name of its own");
}

/// The menus' rows for the user's own files, fonts, views and libraries, installed plug-ins' rows,
/// the language rows and the snapping presets' read-only Custom row are left out, and nothing else
/// is.
#[test]
fn rows_that_list_the_users_own_things_are_left_out() {
    fn walk(nodes: &[Node], out: &mut Vec<CommandRef>) {
        for node in nodes {
            match node {
                Node::Item(item) if left_out(item).is_some() => out.push(item.command.clone()),
                Node::Submenu { children, .. } => walk(children, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (_, nodes) in menus::menu_tree() {
        walk(&nodes, &mut out);
    }
    let families = [
        "file.openRecent",
        "file.reopenClosed",
        "type.recentFont",
        "select.recall",
        "view.goto",
        "window.user",
        "perspective.grid.user",
        "app.language",
        "text.setStyle",
        menus::PLACEHOLDER,
        crate::dialogs::perspective_presets::SLOT,
    ];
    let custom = CommandRef::with_params("view.snappingPreset", json!({"preset": "custom"}));
    assert!(out.contains(&custom), "the Custom row is left out");
    let known = |c: &CommandRef| *c == custom || families.iter().any(|f| c.id.starts_with(f)) || menus::lists_plugin(&c.id, &c.params);
    let odd: Vec<_> = out.iter().filter(|c| !known(c)).collect();
    assert!(odd.is_empty(), "{odd:?}");
    let items = menu_bar_items();
    assert!(items.items.iter().any(|item| item.command.params == json!({"size": 12})), "Type › Size is held");
    let fonts = |item: &&MenuBarItem| item.command.id == "text.setStyle" && item.command.params.get("font").is_some();
    assert!(!items.items.iter().any(|item| fonts(&item)), "Type › Font is not");
}

/// Every saved-selection slot a toolbar can hold shows the Saved Selection family's icon, from the
/// command icon set; the bare prefix, slot 0, a slot past the last, a slot with a leading 0 and
/// other suffixes show none.
#[test]
fn a_numbered_command_shows_its_familys_icon() {
    for id in ["select.recall1", "select.recall25"] {
        assert!(can_hold(id), "{id}");
        assert_eq!(icon(id, ToolIcons::Current), Some("dc-recall-selection"), "{id}");
        assert!(super::super::icons::uses_command_icon(id), "{id} does not register the command icon set");
    }
    for id in ["select.recall", "select.recall0", "select.recall26", "select.recall01", "select.recallAll", "select.recall1x"] {
        assert_eq!(icon(id, ToolIcons::Current), None, "{id}");
        assert!(!super::super::icons::uses_command_icon(id), "{id}");
    }
}

/// Each icon in the table is one the app has (the command icon set's are drawings it holds, which
/// this test leaves unregistered), stands for a command a toolbar can hold, and is no other's in the
/// table. Each numbered family's icon is a drawing of the set that no button in the table shows.
#[test]
fn the_icons_are_the_apps() {
    crate::icons::register();
    let lazy = |name: &str| super::super::icons::COMMAND_ICONS.icons.iter().find(|(n, _)| *n == name).map(|(_, svg)| String::from_utf8_lossy(svg));
    let mut seen = HashSet::new();
    for (id, name) in ICONS {
        assert!(can_hold(id), "{id}");
        match lazy(name) {
            Some(svg) => assert_eq!(craft::ui::primitives::check_icon_svg(&svg), Ok(()), "{id}: {name} does not draw"),
            None => assert!(craft::ui::primitives::has_icon(&IconId::new(name)), "{id}: no icon {name}"),
        }
        assert!(seen.insert(*name), "{name} is used twice");
        assert_eq!(icon(id, ToolIcons::Current), Some(*name));
    }
    for (prefix, _, name) in super::super::icons::SLOT_ICONS {
        let svg = lazy(name).unwrap_or_else(|| panic!("{prefix}: {name} is not in the command icon set"));
        assert_eq!(craft::ui::primitives::check_icon_svg(&svg), Ok(()), "{prefix}: {name} does not draw");
        assert!(seen.insert(*name), "{name} is used twice");
    }
    assert_eq!(icon(ALIGN_LEFT, ToolIcons::Current), Some("dc-bar-align-left"));
    assert_eq!(icon(r#"tool.select {"tool":"smartPen"}"#, ToolIcons::Current), crate::panels::command_icon("tool:smartPen", ToolIcons::Current));
    assert_eq!(icon("panel:layers", ToolIcons::Current), crate::state::rail_panel("layers").map(|p| p.2));
    // Type › Size › 12 pt.
    let without = r#"text.setStyle {"size":12}"#;
    assert!(can_hold(without), "{without}");
    assert_eq!(icon(without, ToolIcons::Current), None, "no placeholder");
    for by in ["lines", "words", "glyphs", "paragraphs"] {
        let id = format!(r#"addon.cleanup.breakText {{"by":"{by}"}}"#);
        let drawing = format!("dc-break-text-{by}");
        assert!(can_hold(&id), "{id}");
        assert_eq!(icon(&id, ToolIcons::Current), Some(drawing.as_str()), "{id}");
        assert!(super::super::icons::uses_command_icon(&id), "{id}");
    }
    for item in &menu_bar_items().items {
        for tools in [ToolIcons::Current, ToolIcons::Classic] {
            assert_ne!(icon(&item.id, tools), Some("rect_dashed"), "{}: the icon of a tool with none", item.id);
        }
    }
}

/// Each button a toolbar can hold that shows its label is an entry of `text_buttons.txt`, which
/// `cargo xtask icons` checks from the source, and each entry is such a button. An installed plug-in's
/// commands, panels and effects bring no icon.
#[test]
fn a_button_without_an_icon_is_listed_as_text() {
    fn matches(pattern: &str, id: &str) -> bool {
        let Some((start, rest)) = pattern.split_once('*') else { return pattern == id };
        let Some(mut left) = id.strip_prefix(start) else { return false };
        let Some((middle, end)) = rest.rsplit_once('*') else { return left.ends_with(rest) };
        for part in middle.split('*') {
            let Some(at) = left.find(part) else { return false };
            left = &left[at + part.len()..];
        }
        left.ends_with(end)
    }
    let of_plugin = |id: &str| {
        let panel = id.strip_prefix("panel:").and_then(crate::panels::plugin_panel::parse);
        let effect = id.strip_prefix("effect:").and_then(vectorcraft_plugins::effect::plugin_id);
        vectorcraft_engine::cmd::plugin::is_command_id(id) || panel.is_some() || effect.is_some()
    };
    let listed: Vec<&str> = include_str!("../text_buttons.txt")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with("reason:"))
        .collect();
    let of_menus = menu_bar_items();
    let of_menus = of_menus.items.iter().filter(|item| item.built()).map(|item| item.id.clone());
    let results = palette::items().into_iter().map(|(_, id)| id).filter(|id| palette::is_command(id));
    let ids: Vec<String> = results.chain(of_menus).filter(|id| !of_plugin(id)).collect();
    assert!(ids.iter().any(|id| id == CMYK) && ids.iter().any(|id| id == "object.group"), "{} buttons", ids.len());
    let text: Vec<&String> = ids.iter().filter(|id| icon(id, ToolIcons::Current).is_none()).collect();
    let missing: Vec<_> = text.iter().filter(|id| !listed.iter().any(|entry| matches(entry, id))).collect();
    assert!(missing.is_empty(), "no icon and no entry in text_buttons.txt: {missing:#?}");
    let stale: Vec<_> = listed.iter().filter(|entry| !text.iter().any(|id| matches(entry, id))).collect();
    assert!(stale.is_empty(), "entries of text_buttons.txt that no button needs: {stale:#?}");
}

/// A click on a button gives its command no params, so the table holds no command that is named for
/// the choice it makes and clears that choice without one. Each of the table's engine commands that
/// is no menu row and whose label starts with Select or Highlight runs here with an object selected
/// and with a slice selected: something stays selected, and so does the Variables panel's
/// highlighted row. A toolbar holds Select › Object › Slices, which selects the slices.
#[test]
fn a_button_named_for_a_choice_does_not_clear_it() {
    let choosers: Vec<&str> = ICONS
        .iter()
        .filter_map(|(id, _)| vectorcraft_engine::find_command(id))
        .filter(|c| c.menu.is_empty() && ["Select ", "Highlight "].iter().any(|verb| c.label.starts_with(verb)))
        .map(|c| c.id)
        .collect();
    assert!(choosers.contains(&"select.similar"), "{choosers:?}");
    for id in choosers {
        for slice in [false, true] {
            let mut app = app();
            app.run("variable.define", json!({"name": "Name", "kind": "text"})).unwrap();
            app.run("variable.highlight", json!({"variable": "Name"})).unwrap();
            if slice {
                app.run("object.slice.create", json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
            } else {
                app.run("select.all", json!({})).unwrap();
            }
            // One that finds nothing to select may fail: the selection stays then too.
            let result = app.run(id, json!({}));
            let st = app.session.active().unwrap();
            assert!(!st.selection.objects.is_empty() || !st.selection.slices.is_empty(), "{id} deselects everything: {result:?}");
            assert_eq!(st.variables_highlight.as_deref(), Some("Name"), "{id}");
        }
    }
    for id in ["object.slice.select", "variable.highlight"] {
        assert!(!can_hold(id), "a toolbar holds no {id} button");
    }
    assert!(can_hold("select.object.slices"));
}

/// Every number of a numbered command shows its family's icon and counts as a button that registers
/// the command icon set ([`super::super::icons::register_for`] asks `uses_command_icon`); the id
/// without a number, a number past the last command, a leading zero, other characters after the
/// number and params do not.
#[test]
fn numbered_commands_share_their_familys_icon() {
    use super::super::icons::uses_command_icon;
    for id in ["view.goto1", "view.goto12", "view.goto25"] {
        assert_eq!(icon(id, ToolIcons::Current), Some("dc-go-to-saved-view"), "{id}");
        assert!(uses_command_icon(id), "{id} counts toward registering the command icon set");
    }
    for id in ["view.goto", "view.goto26", "view.goto0", "view.goto07", "view.goto3x", r#"view.goto3 {"n":3}"#, "view.gotoNext"] {
        assert_eq!(icon(id, ToolIcons::Current), None, "{id}");
        assert!(!uses_command_icon(id), "{id}");
    }
}

#[test]
fn user_library_slots_share_their_family_icons() {
    for (prefix, name) in [
        ("window.userSwatchLibrary", "dc-user-swatch-library"),
        ("window.userGraphicStyleLibrary", "dc-user-style-library"),
        ("window.userSymbolLibrary", "dc-user-symbol-library"),
        ("window.userBrushLibrary", "dc-user-brush-library"),
    ] {
        let ids = [1, 10].map(|slot| format!("{prefix}{slot}"));
        let panel = shown(&ids.each_ref().map(String::as_str), |app, ui| {
            let width = craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| craft::ui::rails::RailDensity::Regular.button(cx.tokens));
            ui.scope(|ui| {
                ui.set_width(width);
                draw(app, ui);
            });
        });
        for label in ["1", "10"] {
            assert!(panel.painted_runs(label).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect)), "{prefix}{label}");
        }
        for id in &ids {
            assert!(can_hold(id), "{id}");
            assert_eq!(icon(id, ToolIcons::Current), Some(name), "{id}");
        }
        assert_eq!(icon(prefix, ToolIcons::Current), None, "{prefix}");
        assert_eq!(icon(&format!("{prefix}11"), ToolIcons::Current), None, "{prefix}");
    }
}

#[test]
fn recent_file_slots_show_their_numbers_in_one_column() {
    let panel = shown(&["file.openRecent1", "file.openRecent30"], |app, ui| {
        let width = craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| craft::ui::rails::RailDensity::Regular.button(cx.tokens));
        ui.scope(|ui| {
            ui.set_width(width);
            draw(app, ui);
        });
    });
    for label in ["1", "30"] {
        assert!(panel.painted_runs(label).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect)), "{label}");
    }
    for id in ["file.openRecent1", "file.openRecent9", "file.openRecent30"] {
        assert!(can_hold(id), "{id}");
        assert_eq!(icon(id, ToolIcons::Current), Some("dc-open-recent"), "{id}");
        assert!(super::super::icons::uses_command_icon(id), "{id}");
    }
    assert_eq!(icon("app.home", ToolIcons::Current), Some("home"));
    assert!(!super::super::icons::uses_command_icon("app.home"));
}

/// Recent Font 1 to 15 share one icon, each with its number under it; the id without a number, 0, a
/// number past the last and a leading zero have none.
#[test]
fn recent_font_slots_share_one_icon() {
    let panel = shown(&["type.recentFont1", "type.recentFont15"], |app, ui| {
        let width = craft::ui::style::StyleCx::with_root(ui.ctx(), |cx| craft::ui::rails::RailDensity::Regular.button(cx.tokens));
        ui.scope(|ui| {
            ui.set_width(width);
            draw(app, ui);
        });
    });
    for label in ["1", "15"] {
        assert!(panel.painted_runs(label).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(*rect)), "{label}");
    }
    for n in 1..=crate::MAX_RECENT_FONTS {
        let id = format!("type.recentFont{n}");
        assert!(can_hold(&id), "{id}");
        assert_eq!(icon(&id, ToolIcons::Current), Some("dc-recent-font"), "{id}");
        assert!(super::super::icons::uses_command_icon(&id), "{id}");
    }
    for id in ["type.recentFont", "type.recentFont0", "type.recentFont16", "type.recentFont01"] {
        assert_eq!(icon(id, ToolIcons::Current), None, "{id}");
    }
}
