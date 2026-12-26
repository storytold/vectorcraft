use craft::menu::Node;

use super::*;
use crate::i18n::LangExt;

/// The nodes of the top-level menu `title`.
fn menu_nodes(title: &str) -> Vec<Node> {
    menu_tree().into_iter().find(|(name, _)| *name == title).map(|(_, children)| children).unwrap_or_default()
}

/// The children of the submenu `label` among `nodes`.
fn submenu_nodes<'a>(nodes: &'a [Node], label: &str) -> Option<&'a [Node]> {
    nodes.iter().find_map(|n| match n {
        Node::Submenu { label: l, children, .. } if l == label => Some(children.as_slice()),
        _ => None,
    })
}

/// `(label, command id, params)` of the command items directly among `nodes`.
fn command_rows(nodes: &[Node]) -> Vec<(&str, &str, &Value)> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Item(it) => Some((it.label.as_str(), it.command.id.as_str(), &it.command.params)),
            _ => None,
        })
        .collect()
}

/// The command ids of the items labelled `label` directly among `nodes`.
fn ids_labelled(nodes: &[Node], label: &str) -> Vec<String> {
    command_rows(nodes).into_iter().filter(|(l, ..)| *l == label).map(|(_, id, _)| id.to_string()).collect()
}

/// The positions of the separators among `nodes`.
fn separators(nodes: &[Node]) -> Vec<usize> {
    nodes.iter().enumerate().filter(|(_, n)| matches!(n, Node::Separator)).map(|(i, _)| i).collect()
}

/// The label the built bar shows for `id`, with the step-naming wording (Undo Move) applied.
fn shown_label(app: &mut VectorcraftApp, id: &str) -> Option<String> {
    let ctx = crate::testing::ui_context();
    crate::menus::model::refresh(app, &ctx);
    // The bar keeps an item's own label; the row shows its state's title, which the model makes so.
    let app = &*app;
    app.menus.bar.items().into_iter().find(|it| it.command.id == id).map(|it| crate::menus::shown_label(app, id, &it.command.params, &it.label))
}

/// One frame of the whole app on `ctx`, with `events` as the host's input.
fn app_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw =
        egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))), ..Default::default() };
    crate::testing::app_frame(app, ctx, raw);
}

/// The first open dialog and its fields.
fn open_dialog(app: &VectorcraftApp) -> (craft::ui::dialog::OpenDialog, serde_json::Map<String, Value>) {
    let dialog = crate::tests::picks::open_dialogs(app).into_iter().next().expect("a dialog is open");
    let fields = match &dialog.fields {
        Some(Value::Object(fields)) => fields.clone(),
        _ => serde_json::Map::new(),
    };
    (dialog, fields)
}

/// A text field of an open dialog's fields.
fn text_of(fields: &serde_json::Map<String, Value>, key: &str) -> String {
    fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Sets `fields` on the open dialog, then confirms it (`ok`) or cancels it.
fn answer_open(app: &mut VectorcraftApp, fields: Value, ok: bool) {
    let (dialog, _) = open_dialog(app);
    let fields: Vec<(&str, Value)> = fields.as_object().into_iter().flatten().map(|(k, v)| (k.as_str(), v.clone())).collect();
    crate::tests::picks::answer_dialog(app, dialog.id, &fields, ok);
}

#[test]
fn view_snapping_submenu_keeps_top_level_commands_and_shortcuts() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests_synthetic::key_frame(&mut app, &ctx, vec![]);
    let view = menu_nodes("View");
    let items = submenu_nodes(&view, "Snapping").expect("View › Snapping");
    let expected = [
        ("Allow Snapping", "view.allowSnapping"),
        ("Snap to Point", "view.snapToPoint"),
        ("Snap to Grid", "view.snapToGrid"),
        ("Snap to Pixel", "view.snapToPixel"),
        ("Snap to Glyph", "view.snapToGlyph"),
        ("Snap Only to the Active Artboard", "view.snapActiveArtboardOnly"),
        ("Snap Only Inside the Isolated Group", "view.snapIsolatedGroupOnly"),
        ("Pixel Snapping Options…", "view.snapToPixel.options"),
        ("Snap to Glyph Options…", "view.snapToGlyph.options"),
    ];
    let commands: Vec<_> = command_rows(items).into_iter().map(|(label, id, _)| (label, id)).collect();
    assert_eq!(commands, expected);
    let after_a_separator = |first: &dyn Fn(&Node) -> bool| items.windows(2).any(|pair| matches!(pair[0], Node::Separator) && first(&pair[1]));
    assert!(after_a_separator(&|n| matches!(n, Node::Item(it) if it.label == "Snap to Point")), "the modes are a group");
    assert!(after_a_separator(&|n| matches!(n, Node::Submenu { label, .. } if label == "Presets")), "the presets start a group");
    let entries = menu_entries(&app);
    for (_, id) in &expected[1..5] {
        let top = entries.iter().find(|e| e.path == ["View"] && e.command.as_deref() == Some(id)).unwrap();
        let nested = entries.iter().find(|e| e.path == ["View", "Snapping"] && e.command.as_deref() == Some(id)).unwrap();
        assert_eq!(top.shortcut, nested.shortcut, "{id}");
        assert_eq!(top.shortcut, shortcut_of(&app, id).map(|c| c.to_string()).unwrap_or_default(), "{id}");
    }
    let previous_lang = crate::i18n::current();
    crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
    model::refresh(&mut app, &ctx);
    let view = app.menus.bar.menus.iter().find(|m| m.title == tl!("View")).unwrap();
    let translated = tl!("Snapping").to_string();
    let localized = submenu_nodes(&view.children, &translated).is_some();
    crate::i18n::set_current(previous_lang);
    assert!(localized, "the built menu uses the localized Snapping label");
    assert_ne!(translated, "Snapping");
}

/// View › Smart Guides starts with the switch, which keeps its shortcut there, and ends with the way to the Preferences
/// page. It lists the rotation choices once and leaves the snapping limits to View › Snapping.
#[test]
fn view_smart_guides_submenu_has_the_switch_first_and_preferences_last() {
    let view = menu_nodes("View");
    let items = submenu_nodes(&view, "Smart Guides").expect("View › Smart Guides");
    let rows = command_rows(items);
    assert_eq!(rows.first().map(|r| (r.0, r.1)), Some(("Smart Guides", "view.smartGuides")));
    assert_eq!(rows.last().map(|r| (r.0, r.1)), Some(("Smart Guides Preferences…", "view.smartGuides.preferences")));
    assert_eq!(ids_labelled(items, "Angle Ticks While Rotating"), ["view.smartGuides.rotationAngleTicks"]);
    assert_eq!(ids_labelled(items, "Level Guides While Rotating"), ["view.smartGuides.rotationLevelGuides"]);
    // The snapping limits are in View › Snapping alone.
    assert!(ids_labelled(items, "Snap Only to the Active Artboard").is_empty());

    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests_synthetic::key_frame(&mut app, &ctx, vec![]);
    let entries = menu_entries(&app);
    let switch = entries.iter().find(|e| e.path == ["View", "Smart Guides"] && e.command.as_deref() == Some("view.smartGuides")).unwrap();
    assert!(!switch.shortcut.is_empty(), "the switch shows its shortcut");
    assert_eq!(switch.shortcut, shortcut_of(&app, "view.smartGuides").map(|c| c.to_string()).unwrap_or_default());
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

/// A choice's command flips the preference that `prefs.get` reads, keeps Smart Guides as they are, adds no undo step and
/// refuses parameters without changing anything.
#[test]
fn a_smart_guides_choice_flips_its_preference_alone() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    app.ui.view.smart_guides = false;
    let undo = app.session.active().unwrap().history.undo.len();
    for (id, key) in [
        ("view.smartGuides.rotationAngleTicks", "rotationAngleTicks"),
        ("view.smartGuides.transformTools", "transformToolsGuides"),
        ("view.allowSnapping", "allowSnapping"),
        ("view.snapActiveArtboardOnly", "snapActiveArtboardOnly"),
    ] {
        let before = app.run("prefs.get", json!({"key": key})).unwrap().as_bool().unwrap();
        assert!(app.run(id, json!({"value": true})).is_err(), "{id} takes no parameters");
        assert_eq!(app.run("prefs.get", json!({"key": key})).unwrap(), json!(before), "{id}: a refused call changes nothing");
        assert_eq!(app.run(id, json!({})).unwrap(), json!(!before), "{id} returns the new state");
        assert_eq!(app.run("prefs.get", json!({"key": key})).unwrap(), json!(!before), "{id} sets {key}");
        assert_eq!(checked(&app, id, &Value::Null), Some(!before), "{id}: the row shows it");
        assert_eq!(app.ui.engine_prefs[key], json!(!before), "{id}: the preferences to save hold it");
    }
    assert!(!app.ui.view.smart_guides, "no choice turns Smart Guides on");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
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

#[test]
fn snapping_menu_clicks_toggle_view_state_and_painted_checkmarks() {
    use crate::tests::panel_harness::Panel;
    use craft::behavior::Mixed;

    // Draw the model's real Snapping children in a small menu bar, without the top-level
    // duplicate rows, so each pointer target and its checkmark have an unambiguous name.
    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        model::refresh(app, ui.ctx());
        let view = app.menus.bar.menus.iter().find(|m| m.title == "View").unwrap();
        let items = submenu_nodes(&view.children, "Snapping").unwrap().to_vec();
        let bar = craft::tracked::Tracked::new(craft::menu::MenuBar::new(vec![craft::menu::Menu::new("Snapping", items)]));
        craft::menu::MenuBarUi::new(&bar).show(ui);
    }
    let states = |app: &VectorcraftApp| {
        let v = &app.ui.view;
        [app.session.prefs.allow_snapping, v.snap_to_point, v.snap_to_grid, v.snap_to_pixel, v.snap_to_glyph]
    };
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let mut menu = Panel::new(app, draw);
    menu.click("Snapping");
    for (index, (label, id)) in [
        ("Allow Snapping", "view.allowSnapping"),
        ("Snap to Point", "view.snapToPoint"),
        ("Snap to Grid", "view.snapToGrid"),
        ("Snap to Pixel", "view.snapToPixel"),
        ("Snap to Glyph", "view.snapToGlyph"),
    ]
    .into_iter()
    .enumerate()
    {
        for _ in 0..2 {
            let before = states(&menu.app());
            assert!(menu.enabled(label), "{id}");
            assert_eq!(checked(&menu.app(), id, &Value::Null), Some(before[index]), "{id}");
            // The shared renderer exposes the state of the row's drawn checkmark.
            assert_eq!(menu.toggled(label), Some(Mixed::Same(before[index])), "{id}");
            menu.click(label);
            let mut expected = before;
            expected[index] = !expected[index];
            assert_eq!(states(&menu.app()), expected, "{id} must toggle only its own state");
            assert_eq!(checked(&menu.app(), id, &Value::Null), Some(expected[index]), "{id}");
            menu.click("Snapping");
            assert_eq!(menu.toggled(label), Some(Mixed::Same(expected[index])), "{id}");
        }
    }
    assert!(menu.enabled("Pixel Snapping Options…"));
    assert_eq!(menu.toggled("Pixel Snapping Options…"), None);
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

/// An app with a new document whose installed fonts are cataloged, after the frames that build its first menus and the
/// window's keymap. Each test that uses it runs in a process of its own ([`crate::testing::in_own_process`]): the menus'
/// key holds the installed plug-ins' revision and the fonts' generation, which are the whole process's, so a plug-in
/// that another test installs, or a font it adds, rebuilds this app's menus.
fn settled_app() -> (VectorcraftApp, egui::Context) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    // The scan of the installed fonts, which the app starts, changes the fonts' generation when it ends: wait for it.
    vectorcraft_text::FontDb::global().family_list();
    app.run("file.new", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// A key press that a dialog takes builds the menus' states again once: the frames after it, with no press, keep them.
/// The same key with no dialog or field to take it keeps them.
#[test]
fn a_key_press_a_dialog_takes_rebuilds_the_menus_once() {
    if !crate::testing::in_own_process("menus::tests::a_key_press_a_dialog_takes_rebuilds_the_menus_once") {
        return;
    }
    let (mut app, ctx) = settled_app();
    // F20 runs no command and changes nothing the menus show.
    let press = |pressed| egui::Event::Key { key: egui::Key::F20, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    let rebuilds = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        let before = app.menus.rebuilds;
        app_frame(app, &ctx, events);
        for _ in 0..4 {
            app_frame(app, &ctx, vec![]);
        }
        app.menus.rebuilds - before
    };
    assert_eq!(rebuilds(&mut app, vec![]), 0, "idle frames keep the menus");
    assert_eq!(rebuilds(&mut app, vec![press(true), press(false)]), 0, "a key nothing takes keeps the menus");
    app.run("file.documentSetup", json!({})).unwrap();
    rebuilds(&mut app, vec![]);
    // No field of the dialog has the keys: the dialog itself takes them.
    ctx.memory_mut(|m| {
        if let Some(field) = m.focused() {
            m.surrender_focus(field);
        }
    });
    rebuilds(&mut app, vec![]);
    assert!(app.any_dialog_open(), "Document Setup is open");
    assert!(!craft::ui::runtime::windows::WindowHost::of(&ctx).typing(), "no text field has the keys");
    assert_eq!(rebuilds(&mut app, vec![press(true), press(false)]), 1, "a key the dialog takes rebuilds the menus once");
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

/// A view turned by the canvas's navigation (a Shift+drag on the canvas), with no command and no document change, moves
/// View › Rotate View's check to the angle it was turned to.
#[test]
fn a_view_turned_on_the_canvas_moves_the_rotate_view_check() {
    use craft::ui::runtime::commands::CommandState;
    if !crate::testing::in_own_process("menus::tests::a_view_turned_on_the_canvas_moves_the_rotate_view_check") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let rows: Vec<CommandRef> = app.menus.bar.items().into_iter().filter(|it| it.command.id == "view.rotate").map(|it| it.command.clone()).collect();
    let angle = |row: &CommandRef| row.params["angle"].as_f64().unwrap_or(0.0);
    let turned = rows.iter().find(|row| angle(row) != 0.0).expect("Rotate View lists an angle other than 0").clone();
    let checked = |app: &VectorcraftApp, row: &CommandRef| app.menus.states.get(row).and_then(CommandState::is_checked) == Some(true);
    assert!(!checked(&app, &turned), "the view starts unturned");
    app.view_mut().expect("a view").rotation = angle(&turned);
    for _ in 0..2 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert!(checked(&app, &turned), "the angle the view is turned to is checked");
}

/// A font added to the fonts the whole process shares builds the menus again with no input, Type › Font then lists it,
/// and the idle frames after that keep the menus.
#[test]
fn a_new_font_rebuilds_the_menus() {
    const FAMILY: &str = "Menurebuild Sans";
    if !crate::testing::in_own_process("menus::tests::a_new_font_rebuilds_the_menus") {
        return;
    }
    let (mut app, ctx) = settled_app();
    let lists =
        |app: &VectorcraftApp| app.menus.bar.items().into_iter().any(|it| it.command.id == "text.setStyle" && it.command.params["font"] == FAMILY);
    assert!(!lists(&app));
    let font = vectorcraft_text::test_fonts::named_copy(false, (FAMILY, "Regular", "Version 1.000", "MenurebuildSans-Regular"));
    let before = app.menus.rebuilds;
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds")), 1);
    app_frame(&mut app, &ctx, vec![]);
    assert!(app.menus.rebuilds > before, "the new font rebuilds the menus");
    assert!(lists(&app), "Type › Font lists {FAMILY}");
    let after = app.menus.rebuilds;
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    assert_eq!(app.menus.rebuilds, after, "idle frames keep the menus");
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

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    assert!(enabled(&app, "type.createFont"));
    app.run("type.createFont", json!({})).unwrap();
    assert!(app.ui.font_studio.as_ref().is_some_and(|studio| studio.open));
}

#[test]
fn help_f1_opens_discover_without_a_document() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let help = menu_nodes("Help");
    assert!(command_rows(&help).iter().any(|(label, id, _)| (*label, *id) == ("VectorCraft Help…", "help.discover")));
    assert!(enabled(&app, "help.discover"));
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        app_frame(&mut app, &ctx, vec![]);
    }
    // A press and its release, as a keyboard sends them: a second press of a key still down is a repeat.
    let key =
        |key| [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
    app_frame(&mut app, &ctx, key(egui::Key::F1).to_vec());
    assert!(crate::panel_docking::showing(&app.ui, "discover"));
    assert!(app.session.active().is_none());
    app.run("help.discover", json!({})).unwrap();
    assert!(crate::panel_docking::showing(&app.ui, "discover"));

    let tools = app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    let tool = tools["results"].as_array().unwrap().iter().position(|hit| hit["kind"] == "tool" && hit["id"] == "rectangle").unwrap();
    let active_tool = app.session.tool_id();
    let picked = app.run("help.discover.choose", json!({"index": tool})).unwrap();
    assert_eq!(picked["result"]["id"], "rectangle");
    assert!(app.ui.learn_locate.is_some());
    assert_eq!(app.session.tool_id(), active_tool);
    for _ in 0..2 {
        app_frame(&mut app, &ctx, vec![]);
    }
    app_frame(&mut app, &ctx, key(egui::Key::Escape).to_vec());
    assert!(!crate::panel_docking::showing(&app.ui, "discover"));
    app.run("help.discover", json!({})).unwrap();
    app.run("help.discover.back", json!({})).unwrap();
    assert_eq!(app.ui.discover.query, "rectangle");
    assert!(app.ui.discover.selected.is_none());
    // PLAN: assumed `shortcuts.set` takes the tool's binding key `tool:rectangle` as its id
    app.run("shortcuts.set", json!({"id": "tool:rectangle", "shortcut": "Shift+9"})).unwrap();
    let tools = app.run("help.discover.search", json!({"query": "rectangle"})).unwrap();
    assert!(tools["results"].as_array().unwrap().iter().any(|hit| hit["kind"] == "tool" && hit["id"] == "rectangle" && hit["shortcut"] == "Shift+9"));

    let commands = app.run("help.discover.search", json!({"query": "file.newDialog"})).unwrap();
    let command = commands["results"].as_array().unwrap().iter().position(|hit| hit["id"] == "file.newDialog").unwrap();
    app.run("help.discover.choose", json!({"index": command})).unwrap();
    assert!(!app.any_dialog_open());
    assert!(app.session.active().is_none());

    let tutorial = crate::panels::learn::catalog::SKILLS[0].tutorials.first().unwrap();
    let found = app.run("help.discover.search", json!({"query": tutorial.title})).unwrap();
    let index = found["results"].as_array().unwrap().iter().position(|hit| hit["kind"] == "tutorial" && hit["id"] == tutorial.id).unwrap();
    app.run("help.discover.choose", json!({"index": index})).unwrap();
    assert!(app.session.active().is_none());
    let text = crate::tests_labels::painted_text(&mut app, crate::panels::discover::show);
    assert!(text.contains(tutorial.title), "{text}");
    app.ui.discover.focus = true;
    app_frame(&mut app, &ctx, vec![]);
    app_frame(&mut app, &ctx, key(egui::Key::Escape).to_vec());
    assert!(!crate::panel_docking::showing(&app.ui, "discover"));

    app.run("file.new", json!({})).unwrap();
    app.run("help.discover", json!({})).unwrap();
    app.select_tool(vectorcraft_tools::addons::polygonal_lasso::ID);
    let view = app.view_info();
    for (x, y) in [(40.0, 40.0), (80.0, 40.0)] {
        let down = vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Down, x, y);
        let up = vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Up, x, y);
        app.session.pointer(&down, view).unwrap();
        app.session.pointer(&up, view).unwrap();
    }
    assert!(app.session.tool_ends_on_escape(view));
    let canvas_ctx = crate::testing::ui_context();
    app_frame(&mut app, &canvas_ctx, key(egui::Key::Escape).to_vec());
    assert!(!app.session.tool_ends_on_escape(view));
    assert!(crate::panel_docking::showing(&app.ui, "discover"));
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
    assert!(command_rows(&window).iter().any(|(label, id, _)| (*label, *id) == ("Document Bar", "window.documentBar")));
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
        ("view.goto2", "Layers"),
        ("type.recentFont1", "Regular"),
        ("text.setStyle", "Black"),
        ("window.workspace", "Layers"),
        ("plugin.dialog", "Group"),
        ("window.userSwatchLibrary3", "Default"),
    ] {
        assert!(shows_a_name(id, label), "{id} {label}");
    }
    for (id, label) in [("object.group", "Group"), ("window.workspace", "Essentials"), ("effect.apply", "Drop Shadow")] {
        assert!(!shows_a_name(id, label), "{id} {label}");
    }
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

/// A layer target cannot supply Map Art surfaces, from either an effect row or Last Effect.
#[test]
fn map_art_dialogs_require_selected_artwork() {
    for effect in [vectorcraft_effects::CLASSIC_EXTRUDE, vectorcraft_effects::CLASSIC_REVOLVE] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
        app.last_effect = Some((effect.into(), json!({})));
        let dialog_on = |app: &VectorcraftApp| {
            menu_entries(app).iter().find(|row| row.command.as_deref() == Some("effect.dialog") && row.params["effect"] == effect).unwrap().enabled
        };
        assert!(!dialog_on(&app), "no document supplies surfaces");
        assert!(!enabled(&app, "effect.last"));
        let error = app.run("effect.last", json!({})).unwrap_err();
        assert!(error.contains("Select artwork"), "a request without a document explains the missing artwork: {error}");

        app.run("file.new", json!({})).unwrap();
        let layer = app.run("layer.new", json!({"name": "Empty target"})).unwrap()["id"].clone();
        app.run("layer.target", json!({"id": layer})).unwrap();
        assert!(!dialog_on(&app), "a layer target has no selected surface source");
        assert!(!enabled(&app, "effect.last"), "Last Effect opens the same dialog");
        assert!(enabled(&app, "effect.applyLast"), "applying stored settings needs no surface controls");
        for (command, params) in [("effect.dialog", json!({"effect": effect})), ("effect.last", json!({}))] {
            let error = app.run(command, params).unwrap_err();
            assert!(error.contains("Select artwork"), "direct requests explain the missing surface source: {error}");
            assert!(app.three_d_dialog.is_none(), "a refused request opens no dialog");
        }

        let art = app.run("shape.rectangle", json!({"x": 12, "y": 15, "width": 40, "height": 25})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [art]})).unwrap();
        assert!(dialog_on(&app), "selected artwork supplies surfaces");
        assert!(enabled(&app, "effect.last"));
        app.run("effect.dialog", json!({"effect": effect})).unwrap();
        assert!(app.three_d_dialog.is_some());
        app.run("effect.last", json!({})).unwrap();
        assert!(app.three_d_dialog.is_some());
    }
}

#[test]
fn last_effect_dialog_and_view_toggles() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    assert!(!enabled(&app, "effect.last"));
    app.last_effect = Some(("distort.roughen".into(), json!({"size": 9})));
    assert!(enabled(&app, "effect.last"));
    assert_eq!(dynamic_label(&app, "effect.last", "Last Effect…"), "Last Effect: Roughen…");
    app.run("effect.last", json!({})).unwrap();
    // PLAN: the effect dialog's `__effect` and `size` fields need the effect dialog's own typed reader (effects set)
    assert!(app.any_dialog_open(), "Last Effect… opens the effect's dialog");
    for (id, on, off) in [
        ("view.textThreads", "Hide Text Threads", "Show Text Threads"),
        ("view.gradientAnnotator", "Hide Gradient Annotator", "Show Gradient Annotator"),
        ("view.livePaintGaps", "Show Live Paint Gaps", "Hide Live Paint Gaps"),
        ("view.curvatureComb", "Show Curvature Comb", "Hide Curvature Comb"),
        ("type.hiddenCharacters", "Show Hidden Characters", "Hide Hidden Characters"),
        ("view.template", "Hide Template", "Show Template"),
    ] {
        assert_eq!(dynamic_label(&app, id, ""), on);
        app.run(id, json!({})).unwrap();
        assert_eq!(dynamic_label(&app, id, ""), off);
    }
}

/// Edit › Undo and Edit › Redo name the step in the UI language as the History panel lists it: a
/// step that applied an effect by the effect's name as the Effect menu shows it
/// (`i18n::effect_name`), even where the plain row of its English label holds another word, as
/// French does for Feather, and any other step by `panels::history::step_name` of its label.
#[test]
fn undo_and_redo_name_the_step_as_the_history_panel_does() {
    let fr = crate::i18n::Lang::from_code("fr").expect("fr registered");
    crate::i18n::set_current(fr);
    let mut app = app_with_a_rectangle();
    app.run("effect.apply", json!({"effect": "stylize.feather"})).unwrap();
    assert_eq!(app.session.active().unwrap().history.undo.last().map(|h| h.label.as_str()), Some("Feather"));
    let shown = |app: &mut VectorcraftApp, id: &'static str| shown_label(app, id).unwrap_or_else(|| panic!("{id} is not a menu item"));
    let step = |lang, template: &str, name: &str| crate::i18n::fmt(crate::i18n::tr(lang, template), &[("name", name)]);
    let feather = crate::i18n::effect_name(fr, "stylize.feather").expect("the Effect menu names Feather");
    assert_eq!(shown(&mut app, "edit.undo"), step(fr, "Undo {name}", &feather));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(shown(&mut app, "edit.redo"), step(fr, "Redo {name}", &feather));
    // Japanese names a rectangle in other words than English.
    let ja = crate::i18n::Lang::from_code("ja").expect("ja registered");
    crate::i18n::set_current(ja);
    let rectangle = crate::panels::history::step_name(ja, "Rectangle").unwrap_or_else(|| "Rectangle".to_string());
    assert_eq!(shown(&mut app, "edit.undo"), step(ja, "Undo {name}", &rectangle), "a step with a plain row");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(shown(&mut app, "edit.redo"), "Redo Feather");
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

/// Type › Type on a Path › Center on Top and Center on Bottom run `type.pathCenter.top` and
/// `.bottom`, which the command palette also runs without params, and are enabled for type on a
/// closed path only.
#[test]
fn center_on_top_and_bottom_are_type_on_a_path_items() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({})).unwrap();
    let type_menu = menu_nodes("Type");
    let items: Vec<(&str, &str)> = command_rows(submenu_nodes(&type_menu, "Type on a Path").unwrap_or_default())
        .into_iter()
        .filter(|(_, id, params)| id.starts_with("type.pathCenter") && params.is_null())
        .map(|(label, id, _)| (label, id))
        .collect();
    let ids = ["type.pathCenter.top", "type.pathCenter.bottom"];
    assert_eq!(items, [("Center on Top", ids[0]), ("Center on Bottom", ids[1])]);
    let palette = crate::palette::items();
    for (label, id) in items {
        assert!(palette.iter().any(|(l, i)| l == &format!("Type › Type on a Path › {label}") && i == id), "{label}");
    }
    let line = app.run("path.create", json!({"d": "M60 150 L340 150"})).unwrap()["id"].clone();
    let open = app.run("text.createInPath", json!({"path": line, "mode": "onPath", "text": "Along", "at": [60, 150]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [open]})).unwrap();
    assert!(ids.iter().all(|id| !enabled(&app, id)), "type on an open path");
    let square = app.run("path.create", json!({"d": "M60 200 L160 200 L160 300 L60 300 Z"})).unwrap()["id"].clone();
    let closed = app.run("text.createInPath", json!({"path": square, "mode": "onPath", "text": "Round", "at": [60, 200]})).unwrap()["id"].clone();
    app.run("select.set", json!({"ids": [closed]})).unwrap();
    assert!(ids.iter().all(|id| enabled(&app, id)));
    app.run("select.set", json!({"ids": [closed, open]})).unwrap();
    assert!(ids.iter().all(|id| !enabled(&app, id)), "type on a closed path and on an open one");
    // A palette pick runs the command with no params.
    app.run("select.set", json!({"ids": [closed]})).unwrap();
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let fired = Fired::new(craft::menu::CommandRef::new(ids[0]), FireSource::Palette, FirePhase::Press, 0.0);
    crate::shortcuts::run_fired(&mut app, &crate::testing::ui_context(), &fired);
    let doc = &app.session.active().unwrap().doc;
    let start = match &doc.node(vectorcraft_doc::NodeId(closed.as_u64().unwrap())).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => match t.kind {
            vectorcraft_doc::TextKind::OnPath { start, .. } => start,
            ref k => panic!("{k:?}"),
        },
        k => panic!("{k:?}"),
    };
    // Once round, the middle of the top edge an eighth of the way round.
    assert!((start - 0.625).abs() < 1e-6, "{start}");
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

/// A document's 25 views are all listed at the bottom of the View menu, by name, and the last
/// one brings back its zoom, centre and rotation after the view changed.
#[test]
fn every_saved_view_is_listed_at_the_bottom_of_the_view_menu() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    for i in 1..=25 {
        {
            let v = app.view_mut().unwrap();
            (v.zoom, v.center, v.rotation) = (i as f64 / 4.0, craft_geom::Point::new(10.0 * i as f64, -5.0 * i as f64), i as f64);
        }
        invoke(&mut app, "view.saved.new", json!({}));
        answer_open(&mut app, json!({}), true);
    }
    assert_eq!(app.session.active().unwrap().doc.views.len(), 25);
    let entries = menu_entries(&app);
    let at = |id: &str| entries.iter().position(|e| e.command.as_deref() == Some(id));
    let (edit, first, last) = (at("view.saved.edit").unwrap(), at("view.goto1").unwrap(), at("view.goto25").unwrap());
    assert!(edit < first && last == first + 24, "listed in order after Edit Views…");
    assert!(enabled(&app, "view.goto25"));
    assert_eq!(display_label(&app, "view.goto25", "Saved View"), "View 25");
    // The document's 26th view is refused, so there is never one the menu leaves out.
    invoke(&mut app, "view.saved.new", json!({}));
    answer_open(&mut app, json!({}), true);
    assert!(app.any_dialog_open(), "the refused name leaves the dialog open");
    answer_open(&mut app, json!({}), false);
    {
        let v = app.view_mut().unwrap();
        (v.zoom, v.center, v.rotation) = (1.0, craft_geom::Point::new(0.0, 0.0), 0.0);
    }
    assert_eq!(app.run("view.goto25", json!({})).unwrap()["name"], "View 25");
    let v = app.view().unwrap();
    assert_eq!((v.zoom, v.center.x, v.center.y, v.rotation), (6.25, 250.0, -125.0, 25.0));
}

/// Edit Views… is off without a saved view and opens its list on the document's views, the
/// way Edit Selection… does.
#[test]
fn edit_views_opens_its_dialog_on_the_saved_views() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    assert!(!enabled(&app, "view.saved.edit"));
    invoke(&mut app, "view.saved.edit", json!({}));
    assert!(!app.any_dialog_open());
    assert!(app.ui.status.contains("No saved views"), "{}", app.ui.status);
    app.run("view.saved.new", json!({"name": "Detail"})).unwrap();
    app.run("view.saved.new", json!({"name": "Page"})).unwrap();
    assert!(enabled(&app, "view.saved.edit"));
    invoke(&mut app, "view.saved.edit", json!({}));
    let (_, fields) = open_dialog(&app);
    assert_eq!((text_of(&fields, "orig1"), text_of(&fields, "name1")), ("Page".to_string(), "Page".to_string()));
    // Deleting a view takes its slot out of the menu.
    answer_open(&mut app, json!({"deleted0": true}), true);
    assert_eq!(dynamic_label(&app, "view.goto1", ""), "Page");
    assert!(shown_state(&app, "view.goto2", &Value::Null).is_none());
}

fn app_with_a_rectangle() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default()));
    app.run("file.new", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app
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
fn save_selection_asks_for_a_name() {
    let mut app = app_with_a_rectangle();
    invoke(&mut app, "select.save", json!({}));
    let (dialog, fields) = open_dialog(&app);
    assert_eq!(
        (dialog.key.as_deref(), app.command_dialog.label(), text_of(&fields, "name").as_str()),
        (Some("select.save"), Some("Save Selection"), "Selection 1")
    );
    // OK saves under the name typed.
    answer_open(&mut app, json!({"name": "Logo"}), true);
    assert_eq!(app.run("select.savedList", json!({})).unwrap(), json!(["Logo"]));
    // The next one starts from the first free name.
    invoke(&mut app, "select.save", json!({}));
    assert_eq!(text_of(&open_dialog(&app).1, "name"), "Selection 1");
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

/// #8521: a case can be shorter in bytes (`ſ` upper case is `S`): after Change Case the Type tool
/// still selects the characters it changed, so a second Change Case leaves the next one alone.
#[test]
fn change_case_from_the_menu_keeps_the_changed_characters_selected() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("text.create", json!({"x": 40, "y": 40, "text": "ſx"})).unwrap()["id"].as_u64().unwrap();
    let plain = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
        _ => String::new(),
    };
    app.session.select_tool("type", Default::default()).unwrap();
    // Selected from the end back: the anchor stays at the end.
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 0}));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app), "Sx");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(id), 0, 1)));
    assert_eq!(app.session.tool_options()["anchor"], json!(1));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app), "Sx", "the x was never selected");
    // Undo leaves a caret, as after any change the Type tool did not make.
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 2}));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert_eq!(plain(&app), "SX");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(id), 1, 2)));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(plain(&app), "Sx");
    let (_, a, b) = crate::panels::character::text_editing(&app).unwrap();
    assert_eq!(a, b, "nothing selected after Undo");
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

/// #8521: in threaded text, Type > Change Case keeps exactly the changed characters selected, when
/// the case makes them wider and the characters after them flow into the next frame, and when it
/// makes them narrower and characters flow back.
#[test]
fn change_case_from_the_menu_keeps_the_selection_while_threaded_text_flows() {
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
    // "the quick brown fox jumps over the lazy dog and keeps ", in the first frame.
    let word = 54;
    assert!(plain(&app, a).len() > word);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": word}));
    let held = plain(&app, a).len();
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert!(plain(&app, a).len() < held, "the capitals are wider: text flows into the second frame");
    assert_eq!(plain(&app, a)[..word], story[..word].to_uppercase());
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(a), 0, word)));
    let held = plain(&app, a).len();
    invoke(&mut app, "type.changeCase", json!({"case": "lower"}));
    assert!(plain(&app, a).len() > held, "the small letters are narrower: text flows back");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(a), 0, word)));
    assert_eq!(plain(&app, a) + &plain(&app, b), story, "only the selected characters changed");
}

/// Two threaded frames of `lead BBBBBBBBBBBBBBBB tail tail tail` (with the long word in small
/// letters when not `capitals`), at 12 pt: the first is one line deep and as wide as halfway between
/// its line with the long word in small letters and with it in capitals, as point type sets them, so
/// the word in capitals starts the second frame and in small letters fits the first. → (the app, the
/// first frame, the second, the word in small letters and in capitals, the story)
fn frames_a_case_change_flows(capitals: bool) -> (VectorcraftApp, u64, u64, &'static str, &'static str, String) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 600, "height": 300})).unwrap();
    let (lower, upper) = ("bbbbbbbbbbbbbbbb", "BBBBBBBBBBBBBBBB");
    let mut width = |words: String| {
        let id = app.run("text.create", json!({"x": 10, "y": 250, "text": words, "size": 12})).unwrap()["id"].as_u64().unwrap();
        let w = case_text(&app, id).cached_bounds.unwrap().width();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("edit.clear", json!({})).unwrap();
        w
    };
    let (narrow, wide) = (width(format!("lead {lower}")), width(format!("lead {upper}")));
    assert!(wide > narrow + 4.0, "the capitals are wider: {narrow} and {wide}");
    let story = format!("lead {} tail tail tail", if capitals { upper } else { lower });
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": (narrow + wide) / 2.0, "height": 20}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let b = app.run("shape.rectangle", json!({"x": 300, "y": 10, "width": 200, "height": 200})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.run("text.thread.create", json!({})).unwrap();
    if capitals {
        assert!(case_text(&app, b).plain_text().starts_with(upper), "the word in capitals starts the second frame");
    } else {
        assert!(case_text(&app, a).plain_text().starts_with(&format!("lead {lower}")), "the word in small letters fits the first frame");
    }
    (app, a, b, lower, upper, story)
}

/// The type object `id` of the active document.
fn case_text(app: &VectorcraftApp, id: u64) -> vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not type"),
    }
}

/// #8521: when Type > Change Case makes the characters selected at the start of the second frame
/// of a threaded story narrow enough to fit the first frame's last line, they flow back into the
/// first frame, and the Type tool selects them there, not the characters that now start the second
/// frame. Undo puts them back, with the second frame selected as before.
#[test]
fn change_case_from_the_menu_follows_the_changed_characters_into_the_frame_before() {
    let (mut app, a, b, lower, upper, story) = frames_a_case_change_flows(true);
    let plain = |app: &VectorcraftApp, id: u64| case_text(app, id).plain_text();
    let at = plain(&app, a).len();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": upper.len()}));
    invoke(&mut app, "type.changeCase", json!({"case": "lower"}));
    assert_eq!(plain(&app, a)[at..at + lower.len()], *lower, "the small letters fit the first frame");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(a), at, at + lower.len())));
    assert!(app.session.active().unwrap().selection.contains(vectorcraft_doc::NodeId(a)));
    assert_eq!(plain(&app, a) + &plain(&app, b), story.replace(upper, lower), "only the selected characters changed");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(plain(&app, a) + &plain(&app, b), story);
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(b)]);
}

/// #8521: with both frames of the story selected, the changed characters that the capitals push
/// into the second frame are selected there, both frames stay selected, and Undo leaves a caret in
/// the second frame, not a selection over the characters now at those offsets.
#[test]
fn change_case_from_the_menu_with_both_frames_selected_leaves_a_caret_after_undo() {
    let (mut app, a, b, lower, upper, story) = frames_a_case_change_flows(false);
    app.run("select.set", json!({"ids": [a, b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 5, "caret": 5 + lower.len()}));
    invoke(&mut app, "type.changeCase", json!({"case": "upper"}));
    assert!(case_text(&app, b).plain_text().starts_with(upper), "the capitals flowed into the second frame");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(b), 0, upper.len())));
    let both = vec![vectorcraft_doc::NodeId(a), vectorcraft_doc::NodeId(b)];
    assert_eq!(app.session.active().unwrap().selection.objects, both);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(case_text(&app, a).plain_text() + &case_text(&app, b).plain_text(), story);
    let after = crate::panels::character::text_editing(&app);
    assert!(after.is_some_and(|(id, s, e)| id == vectorcraft_doc::NodeId(b) && s == e), "a caret in the second frame: {after:?}");
}

/// #8521: when the characters Change Case selects flow into a frame that cannot be selected (here
/// a locked one), the Type tool keeps editing its frame, with a caret where they were.
#[test]
fn change_case_from_the_menu_leaves_a_caret_when_the_characters_flow_into_a_locked_frame() {
    let (mut app, a, b, lower, upper, story) = frames_a_case_change_flows(true);
    app.run("object.lock", json!({"ids": [a]})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": upper.len()}));
    invoke(&mut app, "type.changeCase", json!({"case": "lower"}));
    assert_eq!(case_text(&app, a).plain_text() + &case_text(&app, b).plain_text(), story.replace(upper, lower));
    assert!(case_text(&app, a).plain_text().contains(lower), "the small letters flowed into the locked frame");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(b), 0, 0)));
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(b)]);
}

/// A story of `w00x w01x …` threaded through three frames, laid out in the fallback font because
/// `family` is not available yet. → (the app with the Type tool chosen, the frames, the story)
fn story_before_its_font(family: &str) -> (VectorcraftApp, [u64; 3], String) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let story: String = (0..80).map(|i| format!("w{i:02}x ")).collect();
    let area = json!({"x": 10, "y": 10, "text": story, "font": family, "size": 12, "area": {"width": 150, "height": 60}});
    let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
    let mut add = |from: u64, rect: Value| app.run("text.thread.add", json!({"from": from, "rect": rect})).unwrap()["id"].as_u64().unwrap();
    let b = add(a, json!([300, 10, 150, 60]));
    let c = add(b, json!([300, 200, 150, 380]));
    app.run("select.set", json!({"ids": [b]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    (app, [a, b, c], story)
}

/// Make `family`, whose glyphs are wider than the fallback font's, available from another session:
/// the documents of the app wait to be laid out in it.
fn add_font_elsewhere(family: &str) {
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let font = vectorcraft_text::test_fonts::named_copy(true, (family, "Regular", "Version 1.000", &postscript));
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds")), 1);
    vectorcraft_engine::Session::new().execute("text.rescanFonts", &json!({})).unwrap();
}

/// The text of `frames` joined in thread order.
fn joined(app: &VectorcraftApp, frames: &[u64]) -> String {
    frames.iter().map(|f| case_text(app, *f).plain_text()).collect()
}

/// The words of frame `id`, each with the byte it starts at.
fn words_of(app: &VectorcraftApp, id: u64) -> Vec<(usize, String)> {
    let text = case_text(app, id).plain_text();
    text.split_whitespace().map(|w| (text.find(w).unwrap(), w.to_owned())).collect()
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

/// An action whose Change Case step names no type, as Insert Menu Item adds it, changes the
/// characters the Type tool selects when it plays, also when the fonts moved them to another frame.
#[test]
fn an_action_changes_the_case_of_the_selected_characters_after_the_fonts_change() {
    use crate::panels::actions::tests_support::{action, push_set};

    const FAMILY: &str = "Casefonts Action Sans";
    if !crate::testing::in_own_process("menus::tests::an_action_changes_the_case_of_the_selected_characters_after_the_fonts_change") {
        return;
    }
    let (mut app, frames, story) = story_before_its_font(FAMILY);
    push_set(&mut app, "Case", vec![action("Capitals", &[("type.changeCase", json!({"case": "upper"}))])]);
    let (at, word) = words_of(&app, frames[1]).pop().unwrap();
    app.session.set_tool_option("textSelection", &json!({"editing": frames[1], "anchor": at, "caret": at + word.len()}));
    add_font_elsewhere(FAMILY);
    app.run("ui.action.play", json!({"action": "Capitals"})).unwrap();
    assert_eq!(joined(&app, &frames), story.replace(&word, &word.to_uppercase()), "only the selected word changes");
    let now = case_text(&app, frames[2]).plain_text().find(&word.to_uppercase()).expect("the word flowed into the third frame");
    assert_eq!(crate::panels::character::text_editing(&app), Some((vectorcraft_doc::NodeId(frames[2]), now, now + word.len())));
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
fn edit_selection_opens_its_dialog_on_the_saved_selections() {
    let mut app = app_with_a_rectangle();
    // Nothing saved yet: the item is off, and invoking it (palette, shortcut) only says so.
    assert!(!enabled(&app, "select.editSaved"));
    invoke(&mut app, "select.editSaved", json!({}));
    assert!(!app.any_dialog_open());
    assert!(app.ui.status.contains("No saved selections"), "{}", app.ui.status);
    app.run("select.save", json!({"name": "Logo"})).unwrap();
    assert!(enabled(&app, "select.editSaved"));
    invoke(&mut app, "select.editSaved", json!({}));
    let (dialog, fields) = open_dialog(&app);
    assert_eq!(dialog.key.as_deref(), Some(crate::dialogs::edit_selection::KIND));
    assert_eq!((text_of(&fields, "orig0"), text_of(&fields, "name0")), ("Logo".to_string(), "Logo".to_string()));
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

/// File › Use Profile Defaults lists every New Document profile, in New Document's order, and is grayed out without a
/// document. Clicking a profile gives the open document that profile's default fill and stroke: here the shipped
/// Print profile puts back the white fill and 1 pt black stroke that the document's Default Graphic Style had before
/// it was redefined.
#[test]
fn use_profile_defaults_lists_the_profiles_and_gives_the_document_their_fill_and_stroke() {
    use crate::tests::panel_harness::Panel;

    const MENU: &str = USE_PROFILE_DEFAULTS;
    const ID: &str = "file.newProfiles.applyDefaults";
    const STYLE: &str = "Default Graphic Style";
    let draw = draw_use_profile_defaults;

    let file = menu_nodes("File");
    let rows: Vec<(String, String, Value)> = command_rows(submenu_nodes(&file, MENU).unwrap_or_default())
        .into_iter()
        .map(|(label, id, params)| (label.to_string(), id.to_string(), params.clone()))
        .collect();
    let expected: Vec<(String, String, Value)> =
        vectorcraft_engine::cmd::newdoc::profile_names().map(|name| (name.to_string(), ID.to_string(), json!({ "name": name }))).collect();
    assert!(!expected.is_empty());
    assert_eq!(rows, expected);

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    assert!(!enabled(&app, ID), "grayed out without a document");
    app.run("file.new", json!({"colorMode": "rgb"})).unwrap();
    let style = |app: &VectorcraftApp| app.session.active().and_then(|st| st.doc.graphic_style(STYLE).map(|g| g.appearance.clone()));
    let paint = |app: &VectorcraftApp| (app.session.paint.fill.clone(), app.session.paint.stroke.clone(), app.session.paint.stroke_width);
    let (shipped_style, shipped_paint) = (style(&app), paint(&app));
    assert!(shipped_style.is_some());
    // The document's Default Graphic Style redefined as no fill and a 0.25 pt stroke.
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    app.run("stroke.set", json!({"weight": 0.25})).unwrap();
    app.run("graphicStyle.redefine", json!({"name": STYLE})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app.run("paint.default", json!({})).unwrap();
    assert_ne!(style(&app), shipped_style);
    assert_ne!(paint(&app), shipped_paint);
    assert!(enabled(&app, ID));

    let mut menu = Panel::new(app, draw);
    menu.click(MENU);
    assert!(menu.menu_item_enabled("Print"));
    menu.click_menu_item("Print");
    let app = menu.app();
    assert_eq!(style(&app), shipped_style, "the shipped Print profile's Default Graphic Style");
    assert_eq!(paint(&app), shipped_paint, "new art starts with the shipped fill and stroke");
}

/// File › Use Profile Defaults.
const USE_PROFILE_DEFAULTS: &str = "Use Profile Defaults";

/// The real File › Use Profile Defaults rows, drawn as a menu of their own so each row has one name.
fn draw_use_profile_defaults(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    model::refresh(app, ui.ctx());
    let file = app.menus.bar.menus.iter().find(|m| m.title == "File").unwrap();
    let items = submenu_nodes(&file.children, USE_PROFILE_DEFAULTS).unwrap().to_vec();
    let bar = craft::tracked::Tracked::new(craft::menu::MenuBar::new(vec![craft::menu::Menu::new(USE_PROFILE_DEFAULTS, items)]));
    craft::menu::MenuBarUi::new(&bar).show(ui);
}

fn write_print_profile_with_broken_color_profile(app: &mut VectorcraftApp, dir: &std::path::Path) -> String {
    let saved = app.session.execute("file.saveCopy", &json!({"compress": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let mut file: Value = serde_json::from_slice(&bytes).unwrap();
    let broken = format!("Profile RGB broken 8350 {}", std::process::id());
    file["profiles"] = json!({ broken.clone(): {"mime": "application/vnd.iccprofile", "data": "AAAA"} });
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("Print.vectorcraft"), serde_json::to_vec(&file).unwrap()).unwrap();
    broken
}

/// A color profile in the profile's file that can't be used is named in the status bar after File › Use Profile
/// Defaults, as New Document names it, and a later profile without warnings clears it.
#[test]
fn use_profile_defaults_says_what_the_profile_could_not_bring() {
    use crate::tests::panel_harness::Panel;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let root = vectorcraft_testkit::TempDir::new("menu-use-profile-defaults");
    let dir = root.join("profiles");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.attach_new_doc_profiles(dir.clone());
    app.run("file.new", json!({"profile": null})).unwrap();
    let broken = write_print_profile_with_broken_color_profile(&mut app, &dir);
    app.ui.status.clear();

    let mut menu = Panel::new(app, draw_use_profile_defaults);
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Print");
    let status = menu.app().ui.status.clone();
    assert!(status.contains(&broken), "the status bar names the color profile: {status:?}");
    // A profile that brings everything clears the earlier warning.
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Web");
    let status = menu.app().ui.status.clone();
    assert!(!status.contains(&broken), "the earlier warning is cleared: {status:?}");
    assert!(status.is_empty());

    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Print");
    menu.app().ui.status = "Find Font warning".to_string();
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Web");
    assert_eq!(menu.app().ui.status, "Find Font warning");
}

/// Playing a recorded Use Profile Defaults step shows the name of an unusable color profile in the status bar.
/// Choosing Web from the File menu clears that warning.
#[test]
fn playing_recorded_profile_defaults_shows_the_profile_warning() {
    use crate::panels::actions::{PLAY_ACTION, START_RECORDING, STOP_RECORDING};
    use crate::tests::panel_harness::Panel;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let root = vectorcraft_testkit::TempDir::new("recorded-use-profile-defaults");
    let dir = root.join("profiles");
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.attach_new_doc_profiles(dir.clone());
    app.run("file.new", json!({"profile": null})).unwrap();
    let recording = app.run(START_RECORDING, json!({})).unwrap();

    let mut menu = Panel::new(app, draw_use_profile_defaults);
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Print");
    let mut app = menu.app();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let broken = write_print_profile_with_broken_color_profile(&mut app, &dir);
    app.status("");
    app.run(PLAY_ACTION, json!({"action": recording["name"]})).unwrap();
    assert!(app.ui.status.contains(&broken), "the status bar names the color profile: {:?}", app.ui.status);
    drop(app);

    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Web");
    let status = menu.app().ui.status.clone();
    assert!(status.is_empty(), "the status bar still shows {status:?}");
}

/// File › Use Profile Defaults › Print shows an error when the Print profile's file contains invalid bytes. A later Web
/// click without warnings clears the error if it is still shown and preserves a status set in the meantime.
#[test]
fn use_profile_defaults_clears_a_previous_error_after_a_successful_retry() {
    use crate::tests::panel_harness::Panel;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let root = vectorcraft_testkit::TempDir::new("menu-use-profile-defaults-retry");
    let dir = root.join("profiles");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Print.vectorcraft"), b"invalid document").unwrap();
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    app.session.attach_new_doc_profiles(dir);
    app.run("file.new", json!({"profile": null})).unwrap();

    let mut menu = Panel::new(app, draw_use_profile_defaults);
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Print");
    let status = menu.app().ui.status.clone();
    assert!(status.contains("the Print profile can't be read"), "the status bar shows the Print error: {status:?}");

    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Web");
    assert!(menu.app().ui.status.is_empty());

    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Print");
    assert_eq!(menu.app().ui.status, status);
    menu.app().ui.status = "Find Font warning".to_string();
    menu.click(USE_PROFILE_DEFAULTS);
    menu.click_menu_item("Web");
    assert_eq!(menu.app().ui.status, "Find Font warning");
}
