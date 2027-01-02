//! Key dispatch through the whole app frame: chord → command → effect.

use egui::{Key, Modifiers};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::testing::panel_harness::Panel;
use crate::tests_synthetic::key_frame;

include!("../tests/support/shortcuts/tests.rs");

/// The right Alt key counts for a chord by its state at the chord's place, whatever it does later in the pass.
#[test]
fn right_alt_state_at_the_chord() {
    let chord = Some(2);
    for (name, changes, place, down_after, expected) in [
        ("held from before the pass", vec![], chord, true, true),
        ("pressed before the chord", vec![(0, true)], chord, true, true),
        ("pressed and released before the chord", vec![(0, true), (1, false)], chord, false, false),
        ("pressed after the chord", vec![(3, true)], chord, true, false),
        ("released after the chord", vec![(3, false)], chord, false, true),
        ("no chord place", vec![(0, true)], None, true, true),
    ] {
        assert_eq!(super::RightAlt { as_ctrl_alt: true, changes, down_after }.held_at(place), expected, "{name}");
    }
}

/// With text loaded from a port and no button down, the shortcuts run commands and choose tools. While the press on
/// the port or the one that places the text is held, they wait.
#[test]
fn shortcuts_run_while_text_is_loaded_and_wait_while_it_is_placed() {
    use vectorcraft_tools::{Cursor, Mods, PointerEvent, PointerKind};

    use crate::canvas::{busy_tool, dispatch};

    for tool in ["selection", "type"] {
        let (mut app, ctx, id) = app_with_overflowing_type(tool);
        let view = app.view_info();
        let empty = craft_geom::Point::new(150.0, 150.0);

        on_its_port(&mut app, id, PointerKind::Down);
        assert!(busy_tool(&app), "{tool}: the press on the port is held");
        on_its_port(&mut app, id, PointerKind::Up);
        assert_eq!(app.session.cursor(empty, Mods::default(), view), Cursor::LoadedText, "{tool}");
        assert!(!busy_tool(&app), "{tool}: no press is held");

        dispatch(&mut app, &PointerEvent::new(PointerKind::Down, empty.x, empty.y), view);
        assert!(busy_tool(&app), "{tool}: a press places the text");
        crate::canvas::drop_press(&mut app);
        assert_eq!(app.session.cursor(empty, Mods::default(), view), Cursor::LoadedText, "{tool}: a dropped press leaves the text loaded");

        key_frame(&mut app, &ctx, typed(Key::P, Modifiers::NONE, "p"));
        assert_eq!(app.session.tool_id(), "pen", "{tool}: P chooses the Pen");
    }
}

/// An app with `tool` chosen and area type selected that holds more text than fits, its context, whose canvas has the
/// keyboard, and the type.
fn app_with_overflowing_type(tool: &str) -> (VectorcraftApp, egui::Context, NodeId) {
    let mut app = new_app();
    let text = json!({"x": 20, "y": 20, "text": "Words that overflow the frame. ".repeat(4), "size": 20, "area": {"width": 100, "height": 40}});
    let id = NodeId(app.session.execute("text.create", &text).unwrap()["id"].as_u64().unwrap());
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    app.select_tool(tool);
    let ctx = ready(&mut app);
    focus_canvas(&mut app, &ctx);
    (app, ctx, id)
}

/// Sends the pointer event `kind` on the out port of area type `id`.
fn on_its_port(app: &mut VectorcraftApp, id: NodeId, kind: vectorcraft_tools::PointerKind) {
    use vectorcraft_tools::text::{Port, port_centre};
    let view = app.view_info();
    let port = {
        let vectorcraft_doc::NodeKind::Text(t) = &app.session.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected type") };
        port_centre(t, Port::Out, 1.0 / view.zoom).unwrap()
    };
    crate::canvas::dispatch(app, &vectorcraft_tools::PointerEvent::new(kind, port.x, port.y), view);
}

/// A command that deletes or locks the type the loaded text came from drops the text. Deselecting the type and a
/// canceled preview of its deletion keep the text loaded.
#[test]
fn loaded_text_is_dropped_with_the_type_it_came_from() {
    use vectorcraft_tools::PointerKind;

    for tool in ["selection", "type"] {
        let (mut app, _, id) = app_with_overflowing_type(tool);
        on_its_port(&mut app, id, PointerKind::Down);
        on_its_port(&mut app, id, PointerKind::Up);
        assert!(app.session.tool_holds_loaded_text(), "{tool}: loaded");
        app.session.execute("select.none", &json!({})).unwrap();
        assert!(app.session.tool_holds_loaded_text(), "{tool}: the type is still there");
        app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        app.session.begin_interaction("Clear").unwrap();
        app.session.preview("edit.clear", &json!({})).unwrap();
        app.session.cancel_interaction().unwrap();
        assert!(app.session.tool_holds_loaded_text(), "{tool}: a canceled preview put the type back");
        app.session.begin_interaction("Clear").unwrap();
        app.session.preview("edit.clear", &json!({})).unwrap();
        app.session.commit_interaction().unwrap();
        assert!(!app.session.tool_holds_loaded_text(), "{tool}: the type is gone");

        app.session.execute("edit.undo", &json!({})).unwrap();
        app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        on_its_port(&mut app, id, PointerKind::Down);
        on_its_port(&mut app, id, PointerKind::Up);
        assert!(app.session.tool_holds_loaded_text(), "{tool}: loaded again");
        app.session.execute("object.lock", &json!({})).unwrap();
        assert!(!app.session.tool_holds_loaded_text(), "{tool}: the type is locked");
    }
}

/// The effect of the open Effect dialog, when the window's top dialog is it (its key is `effect`;
/// the effect is the app's, not a field).
fn open_effect(app: &VectorcraftApp) -> Option<String> {
    (dialog_kind(app).as_deref() == Some("effect")).then(|| app.effect_dialogs.effect.as_ref().map(|o| o.cx.id.clone()))?
}

/// Each Window menu row that shows a panel shows the chord of that panel's shortcut, as production's did, and the
/// rows of the panels with a default key show one. The first frame builds the keymap after its menus, so the menus of
/// the next frame show the chords.
#[test]
fn window_menu_panel_rows_show_their_panels_shortcuts() {
    let mut app = new_app();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, vec![]);
    let rows: Vec<(craft::keymap::CommandRef, Option<craft::keymap::Chord>)> = app
        .menus
        .bar
        .items()
        .into_iter()
        .filter(|it| it.command.id == "window.panel" && it.command.params["toggle"] == true)
        .map(|it| (it.command.clone(), it.shortcut))
        .collect();
    assert!(!rows.is_empty(), "the Window menu lists panels");
    let mut with_keys = 0;
    for (row, chord) in rows {
        let panel = row.params["panel"].as_str().expect("a panel row names its panel");
        let entry = crate::keymap::command_of(&format!("panel:{panel}"));
        assert_eq!(chord, craft::ui::runtime::commands::chord(&ctx, &entry), "{panel}: the row shows its shortcut's chord");
        if crate::shortcut_editor::PANEL_SHORTCUTS.iter().any(|(p, _)| *p == panel) {
            assert!(chord.is_some(), "{panel} has a default key, and its row shows it");
            with_keys += 1;
        }
    }
    assert!(with_keys > 0, "some listed panels have a default key");
}

/// The shortcuts that the row running `id` shows in the menu bar, as the last frame left it, and in the canvas menu opened
/// now: the one its command has in the window's keymap, else the row's own.
fn menu_shortcuts(app: &VectorcraftApp, ctx: &egui::Context, id: &str) -> [Option<String>; 2] {
    let shown = |item: &craft::menu::Item| craft::ui::runtime::commands::chord(ctx, &item.command).or(item.shortcut).map(|chord| chord.to_string());
    let bar = app.menus.bar.items().into_iter().find(|item| item.command.id == id).map(shown);
    let mut nodes = crate::menus::context_items(app);
    crate::menus::shown_labels(app, &mut nodes);
    let row = nodes.iter().find_map(|node| match node {
        craft::menu::Node::Item(item) if item.command.id == id => Some(shown(item)),
        _ => None,
    });
    [bar.expect("a row in the menu bar"), row.expect("a row in the canvas menu")]
}

/// Edit > Clear and Select > All show the shortcut `shortcuts.list` gives their command, and so do their rows in the
/// canvas menu: the default, then each one `shortcuts.set` gives the command, from that call on.
#[test]
fn clear_and_select_all_show_their_shortcuts() {
    let mut app = app_with_a_selected_rectangle();
    app.select_tool(vectorcraft_tools::quickpen::ID);
    let ctx = ready(&mut app);
    // The canvas menu has Delete with the Quick Pen and a selection, and Select All with nothing selected.
    for (id, select) in [("edit.clear", "select.all"), ("select.all", "select.none")] {
        app.session.execute(select, &json!({})).unwrap();
        for given in [None, Some(json!("Cmd+Alt+Shift+F10")), Some(json!("")), Some(Value::Null)] {
            if let Some(shortcut) = &given {
                app.run("shortcuts.set", json!({"id": id, "shortcut": shortcut})).unwrap();
            }
            let key = listed(&mut app, id).into_iter().find(|(row, _)| row == id).expect("a row in the list").1;
            let key = key.as_str().map(str::to_string);
            match &given {
                Some(Value::String(text)) => assert_eq!(key.as_deref().unwrap_or_default(), text, "{id}"),
                _ => assert!(key.is_some(), "{id} has a default shortcut"),
            }
            assert_eq!(item_shortcut(&app, id, Value::Null), key, "{id} right after {given:?}");
            idle(&mut app, &ctx, 2);
            assert_eq!(menu_shortcuts(&app, &ctx, id), [key.clone(), key], "{id} in the frames after {given:?}");
        }
    }
}

/// A click on a Window menu row toggles its panel: it puts a showing panel away and shows it again. Libraries is
/// docked in front with no function key, so neither its flyout nor its shortcut toggles it.
#[test]
fn a_window_menu_click_toggles_its_panel() {
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let mut app = new_app();
    let ctx = ready(&mut app);
    let row = app
        .menus
        .bar
        .items()
        .into_iter()
        .find(|it| it.command.id == "window.panel" && it.command.params["panel"] == "libraries")
        .map(|it| it.command.clone());
    let row = row.expect("a Window › Libraries row");
    let before = crate::panel_docking::showing(&app.ui, "libraries");
    let click = |app: &mut VectorcraftApp| {
        crate::shortcuts::run_fired(app, &ctx, &Fired::new(row.clone(), FireSource::Menu, FirePhase::Press, 0.0));
        key_frame(app, &ctx, vec![]);
        crate::panel_docking::showing(&app.ui, "libraries")
    };
    let once = click(&mut app);
    assert_ne!(once, before, "the first click toggles Libraries");
    assert_eq!(click(&mut app), before, "the second click toggles it back");
}

/// A shortcut on a panel without a function key of its own runs `window.panel` with the params it has: no toggle is
/// added, as production checked.
#[test]
fn other_panel_shortcuts_keep_plain_panel_params() {
    for panel in ["character", "swatches"] {
        let params = super::shortcut_params(&craft::keymap::CommandRef::with_params("window.panel", json!({"panel": panel})));
        assert!(params.get("toggle").is_none(), "{panel} gained toggle");
        assert!(params.get("toggleGroup").is_none(), "{panel} gained toggleGroup");
    }
}

/// A saved `Cmd++` (the recorder's spelling of Shift+`=`) keeps its priority over Superscript with type selected.
#[test]
fn a_saved_plus_shortcut_runs_before_superscript() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let mut overrides = craft::keymap::Overrides::new();
    assert!(overrides.insert("view.fitAll", vec!["Cmd++".to_string()]));
    app.shortcut_overrides = std::sync::Arc::new(overrides);
    let ctx = ready(&mut app);
    focus_canvas(&mut app, &ctx);
    app.run("view.setZoom", json!({"zoom": 37.0})).unwrap();
    key_frame(&mut app, &ctx, tap_over(Key::Plus, Key::Equals, cmd() | Modifiers::SHIFT));
    idle(&mut app, &ctx, 2);
    let st = app.session.active().unwrap();
    let node = st.doc.node(NodeId(id)).unwrap();
    let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("the text object") };
    assert!(!matches!(text.runs[0].style.position, vectorcraft_doc::CharPosition::Superscript(_)), "Fit All keeps the saved Cmd++");
    assert!(app.view().unwrap().fit_zoom.is_some(), "Fit All ran, not Zoom In");
}

/// With Cmd+Enter bound to an effect, the key opens the effect and not the tool's Move dialog.
#[test]
fn cmd_enter_bound_to_an_effect_runs_the_effect_not_the_tool() {
    let mut app = app_with_a_selected_rectangle();
    app.select_tool("selection");
    bind(&mut app, "effect:distort.transform", "Cmd+Enter");
    frame(&mut app, tap(Key::Enter, cmd()));
    assert_eq!(open_effect(&app).as_deref(), Some("distort.transform"), "the effect's, not Move: {:?}", dialog_kind(&app));
}

/// Every shortcut the command specs and the UI commands name is a default of the catalogue.
#[test]
fn all_registered_shortcuts_parse() {
    let snapshot = crate::shortcut_editor::snapshot();
    for platform in [craft::keymap::Platform::Windows, craft::keymap::Platform::Mac, craft::keymap::Platform::Linux] {
        let defs = crate::keymap::catalog_defs(platform, &snapshot);
        // By entry key: Tab's `window.dock` runs the framework's Panels toggle.
        let has = |id: &str| defs.iter().any(|d| crate::keymap::entry_key(&d.command) == id);
        for c in vectorcraft_engine::command_specs() {
            if let Some(s) = c.shortcut
                && !["D", "X", "Shift+X", "/"].contains(&s)
            {
                assert!(has(c.id), "{} has no default for {s} on {platform:?}", c.id);
            }
        }
        for c in crate::menus::UI_COMMANDS {
            if !c.2.is_empty() && c.2 != "F" && c.2 != "Shift+F" {
                assert!(has(c.0), "{} has no default for {} on {platform:?}", c.0, c.2);
            }
        }
    }
}

/// A key on Save Swatch Library…'s command, which saves nothing without a file, opens the Save Swatch Library dialog
/// that Window › Swatch Libraries' item opens, and changes nothing.
#[test]
fn a_key_on_a_command_that_needs_values_opens_the_dialog_that_asks_for_them() {
    let mut app = app_with_shortcut("swatch.library.save", "F");
    let before = undo_len(&app);
    frame(&mut app, press_f());
    assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::save_swatch_library::KIND), "{}", app.ui.status);
    assert_eq!(undo_len(&app), before);
}

/// While the Home screen covers the document, a key on such a command opens nothing, though the dialog's own command
/// runs there; the same key opens the dialog once the document shows.
#[test]
fn a_key_on_a_command_that_needs_values_opens_no_dialog_over_the_home_screen() {
    let mut app = app_with_shortcut("swatch.library.save", "Cmd+Alt+Shift+F9");
    let press = || tap(Key::F9, cmd() | Modifiers::ALT | Modifiers::SHIFT);
    app.run("app.home", json!({})).unwrap();
    assert!(crate::menus::home_covers_document(&app));
    frame(&mut app, press());
    assert_eq!(dialog_kind(&app), None, "the Home screen covers the document");
    app.ui.home = None;
    frame(&mut app, press());
    assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::save_swatch_library::KIND), "{}", app.ui.status);
}

/// A key saved for such a command stays its key: Keyboard Shortcuts lists the command with it, and the key opens the
/// command's dialog.
#[test]
fn a_saved_key_on_a_command_that_needs_values_stays_and_opens_its_dialog() {
    let mut app = app_with_a_selected_rectangle();
    let mut overrides = craft::keymap::Overrides::new();
    assert!(overrides.insert("swatch.library.save", vec!["Cmd+Alt+Shift+F9".to_string()]));
    app.shortcut_overrides = std::sync::Arc::new(overrides);
    let ctx = ready(&mut app);
    let listed = app.run("shortcuts.list", json!({"query": "swatch.library.save"})).unwrap();
    let rows: Vec<_> = listed.as_array().expect("rows").iter().map(|r| (r["id"].clone(), r["overridden"].clone())).collect();
    assert_eq!(rows, [(json!("swatch.library.save"), json!(true))], "Keyboard Shortcuts lists it with its key");
    key_frame(&mut app, &ctx, tap(Key::F9, cmd() | Modifiers::ALT | Modifiers::SHIFT));
    assert_eq!(dialog_kind(&app).as_deref(), Some(crate::dialogs::save_swatch_library::KIND), "{}", app.ui.status);
}

/// While the Type tool edits, a type chord runs the type command and not the object command.
#[test]
fn typing_chords_run_type_commands_not_object_commands() {
    use vectorcraft_doc::Justify;
    type Check = fn(&mut VectorcraftApp, u64) -> bool;
    let (c, shift) = (cmd(), Modifiers::SHIFT);
    let rows: [(&str, Vec<egui::Event>, Check); 7] = [
        ("Cmd+Shift+B is bold, not the bounding box", tap(Key::B, c | shift), |app, _| {
            let face = crate::panels::character::text_style(app).map(|(s, _)| s.font_style).unwrap_or_default();
            app.ui.view.bounding_box && (face.contains("Bold") || app.ui.status.contains("has no Bold style"))
        }),
        ("Cmd+Shift+R aligns right", tap(Key::R, c | shift), |app, id| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.para_at(0).justify == Justify::Right,
            _ => false,
        }),
        ("Cmd+Alt+Q resets tracking and kerning", tap(Key::Q, c | Modifiers::ALT), |app, id| {
            last_style(app, id, "tracking") == json!(0.0) && last_style(app, id, "kerning").is_null()
        }),
        ("Cmd+Alt+K highlights the Kerning field", tap(Key::K, c | Modifiers::ALT), |app, _| {
            app.character_focus == Some(crate::panels::character::Field::Kerning) && dialog_kind(app).is_none()
        }),
        ("Cmd+Shift+X resets the horizontal scale", vec![egui::Event::ModifiersChanged(c | shift), egui::Event::Cut], |app, id| {
            last_style(app, id, "h_scale") == json!(100.0)
        }),
        ("Cmd+Shift+U underlines", tap(Key::U, c | shift), |app, id| last_style(app, id, "underline") == json!(true)),
        ("Cmd+Shift+= is superscript", tap(Key::Equals, c | shift), |app, id| {
            let p = last_style(app, id, "position");
            p.get("kind").unwrap_or(&p) == &json!("superscript")
        }),
    ];
    for (name, events, check) in rows {
        let mut app = new_app();
        let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
        app.session.execute("text.setRangeStyle", &json!({"id": id, "tracking": 200, "kerning": -40, "hScale": 150})).unwrap();
        edit(&mut app, 4, 7);
        frame(&mut app, events);
        assert!(check(&mut app, id), "{name}: {}", app.ui.status);
    }
}

/// A chord the user gives to one of the Type tool's own commands runs it while the tool types, not the app command that
/// has the chord too, here Cmd+Alt+K for the Kerning field.
#[test]
fn a_type_tool_command_given_an_app_commands_chord_runs_on_it_while_typing() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    app.run("shortcuts.set", json!({"id": "typeEditor.step_right", "shortcut": "Cmd+Alt+K"})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::K, cmd() | Modifiers::ALT));
    assert_eq!(last_style(&mut app, id, "tracking"), json!(100.0), "five steps: {}", app.ui.status);
    assert_eq!(app.character_focus, None, "the Kerning field is not highlighted");
}

/// One Two with Two selected in the Type tool, with the shortcuts `set`.
fn typing_with(set: &[(&str, &str)]) -> (VectorcraftApp, egui::Context, u64) {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let mut overrides = craft::keymap::Overrides::new();
    for (key, shortcut) in set {
        assert!(overrides.insert(*key, vec![shortcut.to_string()]));
    }
    app.shortcut_overrides = std::sync::Arc::new(overrides);
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    (app, ctx, id)
}

/// A shortcut that a set gives to one of the Type tool's own commands in the application's scope never runs that command:
/// outside typing the command is off, and while the tool types no shortcut of that scope runs. So the same chord, saved
/// for the tool's copy of Underline, goes to Underline and runs it in both places.
#[test]
fn an_application_shortcut_of_a_type_tool_command_leaves_the_chord_to_the_type_command() {
    let chord = "Cmd+Shift+F13";
    let app_wide = format!("Application: {chord}");
    for typing in [false, true] {
        let (mut app, ctx, id) = typing_with(&[("typeEditor.step_right", &app_wide), ("typeEditor.underline", chord)]);
        if !typing {
            app.select_tool("selection");
            app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
            focus_canvas(&mut app, &ctx);
        }
        assert_eq!(app.session.tool_wants_text(), typing);
        key_frame(&mut app, &ctx, vec![]);
        key_frame(&mut app, &ctx, tap(Key::F13, cmd() | Modifiers::SHIFT));
        assert_eq!(last_style(&mut app, id, "underline"), json!(true), "typing {typing}: {}", app.ui.status);
        assert_eq!(last_style(&mut app, id, "tracking"), json!(0.0), "typing {typing}");
    }
}

/// A double press given to one of the Type tool's own commands runs beside the single press of an app command on the same
/// chord: the first press underlines and the second raises the characters, as the step does with Shift.
#[test]
fn a_double_press_of_a_type_tool_command_runs_while_typing() {
    let (mut app, ctx, id) = typing_with(&[("typeEditor.step_up", "Cmd+Shift+U Cmd+Shift+U")]);
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::U, cmd() | Modifiers::SHIFT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(true), "one press: {}", app.ui.status);
    assert_eq!(last_style(&mut app, id, "baseline_shift"), json!(0.0));
    key_frame(&mut app, &ctx, tap(Key::U, cmd() | Modifiers::SHIFT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(true), "two presses: {}", app.ui.status);
    assert_eq!(last_style(&mut app, id, "baseline_shift"), json!(10.0), "five steps");
}

/// A set can give an app command a chord that one of the Type tool's own commands has by default, here Alt+Up for the
/// leading step, also when the step's entry lists the defaults it kept: the user's choice runs while the tool types.
#[test]
fn an_app_command_given_a_type_tool_commands_default_runs_on_it_while_typing() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let mut set = craft::keymap::Overrides::new();
    assert!(set.insert("type.underline", vec!["Alt+Up".to_string()]));
    assert!(set.insert("typeEditor.step_up", vec!["Alt+Up".to_string(), "Cmd+Alt+Up".to_string()]));
    app.shortcut_overrides = std::sync::Arc::new(set);
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::ALT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(true), "{}", app.ui.status);
}

/// The shortcuts a set gives to the Type tool's own commands are read whichever way the set spells a command. A default
/// with only a hold shortcut beside it, or listed twice (Alt+Left), is the user's choice; one beside another shortcut
/// (Alt+Down) is left from before.
#[test]
fn a_sets_shortcuts_of_the_type_tools_commands_are_its_own_keys() {
    let mut set = craft::keymap::Overrides::new();
    assert!(set.insert("typeEditor.step_right {}", vec!["Cmd+Shift+O".to_string()]));
    assert!(set.insert("typeEditor.step_up", vec!["Alt+Up".to_string(), "Hold P".to_string()]));
    assert!(set.insert("typeEditor.step_down", vec!["Alt+Down".to_string(), "F9".to_string()]));
    assert!(set.insert("typeEditor.step_left", vec!["Alt+Left".to_string(), "Alt+Left".to_string()]));
    let platform = crate::keymap::platform();
    let keys = |texts: &[&str]| texts.iter().map(|text| craft::keymap::Binding::parse(text).unwrap().trigger.effective(platform)).collect();
    assert_eq!(crate::type_editing::own_keys(&set), keys(&["Cmd+Shift+O", "Alt+Up", "F9", "Alt+Left"]));
}

/// A default of a Type tool command beside a shortcut that the keymap drops, on a chord the system reserves or in a scope
/// the app does not have, is the only one that acts, so it is the command's while the tool types. The dropped one is not.
#[test]
fn a_shortcut_the_keymap_drops_does_not_count_beside_a_type_tool_commands_default() {
    let platform = crate::keymap::platform();
    let reserved = craft::keymap::reserved::system(platform)[0].to_string();
    let up = craft::keymap::Binding::parse("Alt+Up").unwrap().trigger.effective(platform);
    for dropped in [reserved.as_str(), "No Such Panel: F9"] {
        let mut set = craft::keymap::Overrides::new();
        assert!(set.insert("typeEditor.step_up", vec!["Alt+Up".to_string(), dropped.to_string()]));
        assert_eq!(crate::type_editing::own_keys(&set).into_iter().collect::<Vec<_>>(), [up], "{dropped}");
    }
}

/// A set can give Underline a shortcut that the keymap drops, in a scope the app does not have, on a chord the system
/// reserves or a hold of a key that cannot be held: Underline keeps its own chord, also while the tool types, and the
/// window's keymap does not take the scope from it.
#[test]
fn a_shortcut_the_keymap_drops_leaves_a_type_command_its_own_while_typing() {
    let reserved = craft::keymap::reserved::system(crate::keymap::platform())[0].to_string();
    for dropped in ["No Such Panel: Cmd+Alt+Shift+F10", reserved.as_str(), "Hold Cmd+P"] {
        let (mut app, ctx, id) = typing_with(&[("type.underline", dropped)]);
        key_frame(&mut app, &ctx, vec![]);
        let keymap = craft::ui::runtime::commands::keymap(&ctx).expect("a frame ran");
        assert!(!keymap.knows_scope(&craft::keymap::Scope::new("No Such Panel").unwrap()));
        key_frame(&mut app, &ctx, tap(Key::U, cmd() | Modifiers::SHIFT));
        assert_eq!(last_style(&mut app, id, "underline"), json!(true), "{dropped}: {}", app.ui.status);
    }
}

/// A second spelling of a Type tool command in a set, which the keymap does not read, takes no shortcut from an app
/// command: Underline keeps its Alt+K while the tool types.
#[test]
fn an_unread_spelling_of_a_type_tool_command_takes_no_key_while_typing() {
    let (mut app, ctx, id) = typing_with(&[("type.underline", "Alt+K"), ("typeEditor.step_right", "F9"), ("typeEditor.step_right {}", "Alt+K")]);
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::K, Modifiers::ALT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(true), "{}", app.ui.status);
}

/// A set can hold a shortcut saved for the Type tool's copy of Underline: Underline's own chord still underlines while
/// the tool types.
#[test]
fn a_saved_shortcut_of_a_type_tool_copy_does_not_replace_the_app_commands() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let mut set = craft::keymap::Overrides::new();
    assert!(set.insert("typeEditor.underline", vec![]));
    app.shortcut_overrides = std::sync::Arc::new(set);
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::U, cmd() | Modifiers::SHIFT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(true), "{}", app.ui.status);
}

/// A saved set can write the params of a Change Case entry its own way, or name the scope of its shortcut: its Alt chord
/// still runs while the Type tool types.
#[test]
fn a_change_case_key_spelled_another_way_in_the_set_runs_while_typing() {
    for (key, shortcut) in [(r#"type.changeCase { "case": "upper" }"#, "Alt+K"), (r#"type.changeCase {"case":"upper"}"#, "Application: Alt+K")] {
        let mut app = new_app();
        let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
        let mut set = craft::keymap::Overrides::new();
        assert!(set.insert(key, vec![shortcut.to_string()]));
        app.shortcut_overrides = std::sync::Arc::new(set);
        let ctx = ready(&mut app);
        edit(&mut app, 4, 7);
        key_frame(&mut app, &ctx, vec![]);
        key_frame(&mut app, &ctx, tap(Key::K, Modifiers::ALT));
        assert_eq!(text_and_layers(&mut app, id).0, "One TWO", "{key} {shortcut}: {}", app.ui.status);
    }
}

// ---- Nudge table (kb.C23) ------------------------------------------------------------------

/// The nudge of `dir` with `mods` on the selection.
fn nudge(app: &mut VectorcraftApp, dir: egui::Vec2, mods: Modifiers) {
    super::nudge(app, dir, craft::keymap::Mods::from_egui(&mods, crate::keymap::platform()), false);
}

const UP: egui::Vec2 = egui::vec2(0.0, -1.0);
const DOWN: egui::Vec2 = egui::vec2(0.0, 1.0);
const LEFT: egui::Vec2 = egui::vec2(-1.0, 0.0);
const RIGHT: egui::Vec2 = egui::vec2(1.0, 0.0);

/// With the Shared Points tool an arrow key moves the corner another shape has at a picked one, or at one of a shape
/// selected whole, too. With Direct Selection, for a pattern-only nudge and when Alt copies a shape, the neighbor stays.
#[test]
fn arrows_move_the_corner_a_neighbor_shares() {
    for (tool, patterns_only, whole, alt, neighbor) in [
        ("sharedPoints", false, false, false, 101.0),
        ("directSelection", false, false, false, 100.0),
        ("sharedPoints", true, false, false, 100.0),
        ("sharedPoints", false, true, false, 101.0),
        ("directSelection", false, true, false, 100.0),
        ("sharedPoints", true, true, false, 100.0),
        ("sharedPoints", false, true, true, 100.0),
    ] {
        let mut app = new_app();
        let mut square = |x: i32| {
            let anchors = json!([{"x": x, "y": 100}, {"x": x + 50, "y": 100}, {"x": x + 50, "y": 150}, {"x": x, "y": 150}]);
            app.session.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap()["id"].as_u64().unwrap()
        };
        let (left, right) = (square(50), square(100));
        app.select_tool(tool);
        if whole {
            app.session.execute("select.set", &json!({"ids": [left]})).unwrap();
        } else {
            app.session.execute("select.anchorsMany", &json!({"items": [{"id": left, "anchors": [[0, 1]]}]})).unwrap();
        }
        super::nudge(&mut app, RIGHT, craft::keymap::Mods { alt, ..Default::default() }, patterns_only);
        let doc = &app.session.active().unwrap().doc;
        let what = format!("{tool}, patterns only {patterns_only}, whole {whole}, Alt {alt}: {}", app.ui.status);
        assert_eq!(doc.node(NodeId(right)).unwrap().path_data().unwrap().subpaths[0].anchors[0].p.x, neighbor, "{what}");
    }
}

/// Mesh points that Direct Selection's marquee picked with a path move with it by an arrow key in one undo step, and
/// the other mesh points stay. Alt copies objects selected whole, and the originals stay as they were.
#[test]
fn arrows_move_mesh_points_picked_with_a_path() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    // The marquee's far corner takes one corner of the square, or all four.
    for (corner, alt) in [((110.0, 20.0), false), ((160.0, 70.0), false), ((160.0, 70.0), true)] {
        let mut app = new_app();
        let mut square = |x: i32| {
            let params = json!({"x": x, "y": 10, "width": 50, "height": 50});
            app.session.execute("shape.rectangle", &params).unwrap()["id"].as_u64().unwrap()
        };
        let (mesh, path) = (square(10), square(100));
        app.session.execute("object.mesh.create", &json!({"ids": [mesh], "rows": 1, "cols": 1})).unwrap();
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool("directSelection");
        let view = app.view_info();
        for (kind, (x, y)) in [(PointerKind::Down, (50.0, -5.0)), (PointerKind::Drag, corner), (PointerKind::Up, corner)] {
            app.session.pointer(&PointerEvent::new(kind, x, y), view).unwrap();
        }
        let state = |app: &VectorcraftApp| {
            let st = app.session.active().unwrap();
            let node = |id| st.doc.node(NodeId(id)).unwrap();
            let vectorcraft_doc::NodeKind::Mesh(grid) = &node(mesh).kind else { panic!("not a mesh") };
            let xs: Vec<f64> = grid.points.iter().map(|p| p.p.x).collect();
            (xs, node(path).path_data().unwrap().anchors().find(|(_, _, a)| a.p.y == 10.0).unwrap().2.p.x, st.history.undo.len())
        };
        let (xs, x, undo) = state(&app);
        assert_eq!((xs, x), (vec![10.0, 60.0, 10.0, 60.0], 100.0));
        super::nudge(&mut app, RIGHT, craft::keymap::Mods { alt, ..Default::default() }, false);
        // The lower right mesh point is in the larger marquee only.
        let lower = if corner.1 > 60.0 { 61.0 } else { 60.0 };
        let moved = if alt { (vec![10.0, 60.0, 10.0, 60.0], 100.0) } else { (vec![10.0, 61.0, 10.0, lower], 101.0) };
        let (xs, x, steps) = state(&app);
        assert_eq!((xs, x), moved, "corner {corner:?}, alt {alt}: {}", app.ui.status);
        assert_eq!(steps, undo + 1, "corner {corner:?}, alt {alt}");
    }
}

/// Alt+arrows step the spacing of selected vertical type, Alt+Shift the baseline and Alt+Cmd by five.
#[test]
fn alt_arrows_rotate_for_selected_vertical_type() {
    let mut app = new_app();
    let vertical = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two", "size": 20, "vertical": true})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [vertical]})).unwrap();
    let (alt, alt_shift, alt_cmd) = (Modifiers::ALT, Modifiers::ALT | Modifiers::SHIFT, Modifiers::ALT | Modifiers::COMMAND);
    for (dir, mods, field, value) in [
        (DOWN, alt, "tracking", 20.0),
        (UP, alt, "tracking", 0.0),
        (LEFT, alt, "leading", 26.0),
        (RIGHT, alt, "leading", 24.0),
        (RIGHT, alt_shift, "baseline_shift", 2.0),
        (LEFT, alt_shift, "baseline_shift", 0.0),
        (DOWN, alt_cmd, "tracking", 100.0),
        (UP, alt_cmd, "tracking", 0.0),
    ] {
        nudge(&mut app, dir, mods);
        assert_eq!(last_style(&mut app, vertical, field), json!(value), "{dir:?} {mods:?}");
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(vertical)]);
    }
}

/// A mixed selection takes the horizontal spacing step, in both selection orders.
#[test]
fn mixed_type_objects_take_horizontal_spacing_chords_in_both_orders() {
    for vertical_first in [true, false] {
        let mut app = new_app();
        let vertical = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One", "size": 20, "vertical": true})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let horizontal = app.session.execute("text.create", &json!({"x": 80, "y": 50, "text": "Two", "size": 20})).unwrap()["id"].as_u64().unwrap();
        let order = if vertical_first { [vertical, horizontal] } else { [horizontal, vertical] };
        app.select_tool("type");
        app.session.execute("select.set", &json!({"ids": order})).unwrap();
        let before = undo_len(&app);
        nudge(&mut app, DOWN, Modifiers::ALT);
        for id in order {
            assert_eq!(last_style(&mut app, id, "leading"), json!(26.0));
        }
        assert_eq!(undo_len(&app), before + 1, "one undo step");
        nudge(&mut app, RIGHT, Modifiers::ALT);
        for id in order {
            assert_eq!(last_style(&mut app, id, "tracking"), json!(20.0));
        }
        assert_eq!(app.session.active().unwrap().selection.objects.len(), 2);
    }
}

#[test]
fn selected_vertical_area_and_path_type_use_vertical_spacing_chords() {
    let mut app = new_app();
    let area_frame = app.session.execute("path.create", &json!({"d": "M10 10 L100 10 L100 100 L10 100 Z"})).unwrap()["id"].as_u64().unwrap();
    let path = app.session.execute("path.create", &json!({"d": "M150 10 L250 10"})).unwrap()["id"].as_u64().unwrap();
    let area =
        app.session.execute("text.createInPath", &json!({"path": area_frame, "mode": "area", "text": "Area", "vertical": true, "size": 20})).unwrap()
            ["id"]
            .as_u64()
            .unwrap();
    let on_path = app
        .session
        .execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Path", "vertical": true, "size": 20}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [area, on_path]})).unwrap();
    nudge(&mut app, DOWN, Modifiers::ALT);
    for id in [area, on_path] {
        assert_eq!(last_style(&mut app, id, "tracking"), json!(20.0));
    }
}

/// With Backtick held, which nudges pattern paint only, Alt with an arrow leaves the spacing of selected type alone
/// and copies neither type nor other art.
#[test]
fn a_pattern_only_alt_arrow_keeps_the_spacing_of_type() {
    let mut app = new_app();
    let params = json!({"x": 20, "y": 50, "text": "One Two", "size": 20});
    let id = app.session.execute("text.create", &params).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let rect = app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let before = ["leading", "tracking"].map(|field| last_style(&mut app, id, field));
    let alt = craft::keymap::Mods { alt: true, ..Default::default() };
    for selected in [rect, id] {
        app.session.execute("select.set", &json!({"ids": [selected]})).unwrap();
        let steps = undo_len(&app);
        for direction in [DOWN, RIGHT] {
            super::nudge(&mut app, direction, alt, true);
        }
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(selected)], "no copy is selected");
        assert_eq!(undo_len(&app), steps, "nothing has a pattern to move");
    }
    assert_eq!(["leading", "tracking"].map(|field| last_style(&mut app, id, field)), before);
    super::nudge(&mut app, DOWN, alt, false);
    assert_eq!(last_style(&mut app, id, "leading"), json!(26.0), "without Backtick the arrow steps the leading");
}

/// Alt+arrows step a selected type object instead of copying it; a rectangle with Alt is copied.
#[test]
fn alt_arrows_step_selected_type_object() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two", "size": 20})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    nudge(&mut app, RIGHT, Modifiers::ALT);
    assert_eq!(last_style(&mut app, id, "tracking"), json!(20.0));
    nudge(&mut app, DOWN, Modifiers::ALT);
    assert_eq!(last_style(&mut app, id, "leading"), json!(26.0));
    nudge(&mut app, UP, Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(last_style(&mut app, id, "baseline_shift"), json!(2.0));
    // Alt+Shift+Left/Right have no spacing action but must not fall through to copy-and-nudge.
    for dir in [LEFT, RIGHT] {
        nudge(&mut app, dir, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(id)]);
    }
    let rect = app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [rect]})).unwrap();
    nudge(&mut app, RIGHT, Modifiers::ALT);
    let selected = &app.session.active().unwrap().selection.objects;
    assert_eq!(selected.len(), 1);
    assert_ne!(selected[0], NodeId(rect), "a non-type object is still copied by Alt+arrow");
}

/// A Hold assignment to a tool stays chosen after release, even with temporary tool shortcuts on.
#[test]
fn a_hold_tool_assignment_takes_priority_over_temporary_tool_shortcuts() {
    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.hold_shortcuts = true;
    app.session.prefs.hold_tool_keys = true;
    app.select_tool("pen");
    bind(&mut app, "tool:selection", "L");
    bind(&mut app, "tool:directSelection", "Hold L");
    let ctx = ready(&mut app);

    key_frame(&mut app, &ctx, press(Key::L, Modifiers::NONE));
    idle(&mut app, &ctx, HOLD_FRAMES);
    assert_eq!(app.session.tool_id(), "directSelection", "the timed Hold assignment wins over L's ordinary tool shortcut");
    key_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key { key: Key::L, physical_key: Some(Key::L), pressed: false, repeat: false, modifiers: Modifiers::NONE }],
    );
    assert_eq!(app.session.tool_id(), "directSelection", "releasing L keeps the tool chosen by its Hold assignment");
    assert!(app.held_tool.is_empty(), "the Hold assignment did not start a temporary tool return");

    key_frame(&mut app, &ctx, press(Key::P, Modifiers::NONE));
    idle(&mut app, &ctx, HOLD_FRAMES);
    assert_eq!(app.session.tool_id(), "pen", "an ordinary tool shortcut is still temporary");
    key_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key { key: Key::P, physical_key: Some(Key::P), pressed: false, repeat: false, modifiers: Modifiers::NONE }],
    );
    assert_eq!(app.session.tool_id(), "directSelection", "the ordinary held shortcut returns to the explicit Hold tool");
}

/// #3296: an Effect menu item takes a shortcut of its own, and pressing it opens that effect's dialog.
#[test]
fn an_effect_menu_item_takes_a_shortcut_of_its_own() {
    let mut app = app_with_a_selected_rectangle();
    assert!(!listed(&mut app, "effect:distort.transform").is_empty(), "Transform is listed");
    bind(&mut app, "effect:distort.transform", "Cmd+Alt+Shift+F11");
    frame(&mut app, tap(Key::F11, cmd() | Modifiers::ALT | Modifiers::SHIFT));
    assert_eq!(open_effect(&app).as_deref(), Some("distort.transform"), "{:?}", dialog_kind(&app));
    assert_eq!(item_shortcut(&app, "effect.dialog", json!({"effect": "distort.transform"})).as_deref(), Some("Cmd+Alt+Shift+F11"));
}

/// A live-effect plug-in installed later takes a shortcut of its own, and the key applies the effect.
#[test]
fn a_live_effect_plugin_installed_later_takes_a_shortcut_of_its_own() {
    use vectorcraft_plugins::wat as tpl;
    let (plugin, effect, key) = ("test.ui.keyedfx", "plugin.test.ui.keyedfx", "effect:plugin.test.ui.keyedfx");
    let install = |params: &str| {
        let src = tpl::module(&tpl::manifest(plugin, "effect", params), tpl::ECHO, "", 1);
        vectorcraft_plugins::registry::install_bytes(&wat::parse_str(src).unwrap()).unwrap();
    };
    let mut app = app_with_a_selected_rectangle();
    let node = NodeId(ids(&app)[0]);
    let effects =
        |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node).unwrap().appearance.effects.iter().filter(|e| e.id == effect).count();
    let chord = "Cmd+Alt+Shift+F6";
    let f6 = || tap(Key::F6, cmd() | Modifiers::ALT | Modifiers::SHIFT);
    assert_eq!(listed(&mut app, effect), vec![]);
    install("{}");
    // The window's keymap takes the plug-in's command in the frame after the install.
    frame(&mut app, vec![]);
    app.run("shortcuts.set", json!({"id": key, "shortcut": chord})).unwrap();
    assert_eq!(listed(&mut app, effect), vec![(key.to_string(), json!(chord))]);
    frame(&mut app, f6());
    assert_eq!(effects(&app), 1, "the key applies the effect");
    assert_eq!(item_shortcut(&app, "effect.apply", json!({ "effect": effect })).as_deref(), Some(chord));
    // Removed: no row and no key; the saved shortcut is the effect's again when it comes back.
    vectorcraft_plugins::registry::remove(plugin);
    assert_eq!(listed(&mut app, effect), vec![]);
    install(r#"{"wiggle":{"type":"bool"}}"#);
    assert_eq!(listed(&mut app, effect), vec![(key.to_string(), json!(chord))]);
    frame(&mut app, f6());
    // The effect is applied already: its dialog first asks whether to edit it or add another.
    let asked = app.effect_dialogs.effect.as_ref().map(|o| o.cx.id.clone());
    assert!(app.any_dialog_open() && asked.as_deref() == Some(effect), "{asked:?}: {:?}", dialog_kind(&app));
    assert_eq!(item_shortcut(&app, "effect.dialog", json!({ "effect": effect })).as_deref(), Some(chord));
    vectorcraft_plugins::registry::remove(plugin);
}

/// Keyboard Shortcuts translates a menu path one segment at a time and the label of a built-in
/// item. A filter plug-in's name stays as the plug-in gives it, even when it reads like a command.
#[test]
fn a_filter_plugin_row_translates_its_path_and_not_its_name() {
    let zh = <crate::i18n::Lang as crate::i18n::LangExt>::from_code("zh-hant").unwrap();
    crate::i18n::set_current(zh);
    let entry = |key: &str| crate::shortcut_editor::Entry {
        key: key.into(),
        label: "Group".into(),
        group: "Object › Plug-ins".into(),
        is_tool: false,
        shows_key: false,
        english: None,
    };
    let path = format!("{} › {}", crate::i18n::tr(zh, "Object"), crate::i18n::tr(zh, "Plug-ins"));
    let (filter, command) = (crate::shortcut_editor::shown_name(&entry("plugin:a.b")), crate::shortcut_editor::shown_name(&entry("object.group")));
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_ne!(path, "Object › Plug-ins");
    assert_eq!(filter, format!("{path} › Group"));
    assert_eq!(command, format!("{path} › {}", crate::i18n::tr(zh, "Group")));
}

/// A UI command whose params are all optional and that no item of the menu bar runs can be given a
/// key: Keyboard Shortcuts lists it, and the key opens its dialog or says in the status bar why it
/// cannot.
#[test]
fn a_key_runs_a_ui_command_whose_params_are_all_optional() {
    for id in crate::shortcut_editor::KEY_ONLY_UI {
        let mut app = app_with_a_selected_rectangle();
        let listed = app.run("shortcuts.list", json!({"query": id})).unwrap();
        assert!(listed.as_array().is_some_and(|rows| rows.iter().any(|r| r["id"] == id)), "{id} is listed: {listed}");
        // Rename edits the name in place and Color Picker… opens the framework's picker; other tests
        // check what they open.
        if ["ui.rename", "ui.colorPicker"].contains(&id) {
            continue;
        }
        let ctx = ready(&mut app);
        bind(&mut app, id, "Cmd+Alt+Shift+F12");
        app.ui.status.clear();
        key_frame(&mut app, &ctx, tap(Key::F12, cmd() | Modifiers::ALT | Modifiers::SHIFT));
        key_frame(&mut app, &ctx, vec![]);
        assert!(dialog_kind(&app).is_some() || !app.ui.status.is_empty(), "{id}: the key opens a dialog or reports why not");
    }
}

/// The whole app in a window with room for Keyboard Shortcuts.
fn whole_window(app: VectorcraftApp) -> Panel {
    let mut window = Panel::new(app, |app, ui| {
        app.tick(ui.ctx());
        app.ui(ui);
    });
    window.exact_window(egui::vec2(1600.0, 1000.0));
    window
}

/// "?" typed with Shift and the key at `place` of a US keyboard.
fn question_mark(place: Key) -> Vec<egui::Event> {
    let mut events = tap_over(Key::Questionmark, place, Modifiers::SHIFT);
    events.insert(2, egui::Event::Text("?".into()));
    events
}

/// Records `events` in place of the shortcut `now` of Help › Search Commands in the open Keyboard Shortcuts dialog.
fn record_search_shortcut(window: &mut Panel, now: craft::keymap::Chord, events: Vec<egui::Event>) {
    window.click(&format!("Replace {} for Search Commands…", now.display(crate::keymap::platform())));
    window.frame_with(events);
    window.frame();
}

/// The shortcut that Help › Search Commands has in the open Keyboard Shortcuts dialog.
fn search_shortcut_in_dialog(window: &Panel) -> craft::keymap::Chord {
    let app = window.app();
    let keymap = app.shortcuts_dialog.as_ref().and_then(|dialog| dialog.keymap.as_ref()).expect("the dialog's keymap");
    keymap.shown_chord(&crate::keymap::command_of("help.commandPalette")).expect("the command has a shortcut")
}

/// Opens Keyboard Shortcuts at the row of Help › Search Commands.
fn open_search_shortcut(window: &mut Panel) {
    crate::shortcut_editor::open(&mut window.app());
    window.app().shortcuts_dialog.as_mut().expect("the dialog is open").state.select(&crate::keymap::command_of("help.commandPalette"));
    window.frame();
}

/// A shortcut recorded in Keyboard Shortcuts runs right after OK, as it does in the next session (#16859): "?" on Search
/// Commands, on a US keyboard, where Shift+/ types it, and on a German one, where Shift and the key at the place of the
/// US - do.
#[test]
fn a_question_mark_recorded_in_the_dialog_runs_after_ok_and_in_the_next_session() {
    let default = craft::keymap::Chord::parse("Cmd+Shift+/").unwrap();
    for (layout, place) in [("US", Key::Slash), ("German", Key::Minus)] {
        let mut window = whole_window(new_app());
        open_search_shortcut(&mut window);
        record_search_shortcut(&mut window, default, question_mark(place));
        window.click("OK");
        assert!(window.app().shortcuts_dialog.is_none(), "{layout}: OK closes the dialog");
        let saved = serde_json::to_value(&window.app().ui).unwrap();
        let live = window.app().shortcut_overrides.clone();
        window.frame_with(question_mark(place));
        window.frame();
        assert!(window.app().ui.palette_open, "{layout}: the shortcut runs after OK");

        let mut next = new_app();
        next.ui = serde_json::from_value::<crate::UiState>(saved).unwrap().sanitized();
        crate::shortcut_editor::use_active_set(&mut next);
        assert_eq!(next.shortcut_overrides, live, "{layout}: the next session reads the shortcuts that ran");
        let ctx = ready(&mut next);
        key_frame(&mut next, &ctx, question_mark(place));
        idle(&mut next, &ctx, 1);
        assert!(next.ui.palette_open, "{layout}: the shortcut runs in the next session");
    }
}

/// Cancel in Keyboard Shortcuts after Save keeps the saved shortcut and undoes the edit made after it, and the kept
/// shortcut runs.
#[test]
fn cancel_after_save_keeps_the_saved_shortcut_running() {
    let default = craft::keymap::Chord::parse("Cmd+Shift+/").unwrap();
    let mut app = new_app();
    app.ui.shortcut_sets.save_as("Mine", Default::default(), &crate::shortcut_editor::BUILTINS).unwrap();
    crate::shortcut_editor::use_active_set(&mut app);
    let mut window = whole_window(app);
    open_search_shortcut(&mut window);
    record_search_shortcut(&mut window, default, question_mark(Key::Slash));
    let recorded = search_shortcut_in_dialog(&window);
    assert_ne!(recorded, default, "the dialog recorded the new shortcut");
    window.click("Save");
    record_search_shortcut(&mut window, recorded, tap(Key::F13, Modifiers::NONE));
    assert_eq!(search_shortcut_in_dialog(&window).to_string(), "F13", "the dialog took the edit after Save");
    window.click("Cancel");
    assert!(window.app().shortcuts_dialog.is_none(), "Cancel closes the dialog");
    let texts = [recorded.to_string()];
    {
        let app = window.app();
        let stored = app.ui.shortcut_sets.active_overrides(&crate::shortcut_editor::BUILTINS);
        assert_eq!(app.ui.shortcut_sets.active(), "Mine");
        assert_eq!(stored.get("help.commandPalette"), Some(&texts[..]), "the set keeps what Save stored");
        assert_eq!(app.shortcut_overrides.get("help.commandPalette"), Some(&texts[..]), "and the window uses it");
    }
    window.frame_with(question_mark(Key::Slash));
    window.frame();
    assert!(window.app().ui.palette_open, "the saved shortcut runs");
}

/// The tip of a tool with two shortcuts names both, and the tip of a tool without one names none.
#[test]
fn a_tools_tip_lists_every_shortcut_of_the_tool() {
    let pen = vectorcraft_tools::catalog::tool_info("pen").expect("the Pen tool");
    for (keys, tip) in [(vec!["P", "F13"], "Pen Tool (P, F13)"), (vec![], "Pen Tool")] {
        let mut set = craft::keymap::Overrides::new();
        assert!(set.insert(crate::keymap::stored_key("tool:pen"), keys.into_iter().map(str::to_owned).collect()));
        let mut app = new_app();
        app.ui.shortcut_sets.save_as("Mine", set, &crate::shortcut_editor::BUILTINS).unwrap();
        crate::shortcut_editor::use_active_set(&mut app);
        let ctx = ready(&mut app);
        assert_eq!(crate::toolbar::tip(&ctx, pen), tip);
    }
}

/// The Shared Points tool's tip names Shift+A. A set saved while another command had that key keeps it there, for a
/// command, a panel and a tool before or after Shared Points in the catalog, and the tool's tip then names no key.
#[test]
fn a_saved_shift_a_runs_its_own_command_not_the_shared_points_tool() {
    use crate::keymap::{command_of, stored};
    use craft::ui::runtime::commands::chord;
    let shared = vectorcraft_tools::catalog::tool_info(vectorcraft_tools::shared::ID).expect("the Shared Points tool");
    let own_key = craft::keymap::Chord::parse("Shift+A").unwrap();
    let mut app = new_app();
    let ctx = ready(&mut app);
    assert_eq!(crate::toolbar::tip(&ctx, shared), format!("Shared Points Tool ({})", own_key.display(crate::keymap::platform())));
    for key in ["tool:pen", "tool:groupSelection", "panel:layers", "view.grid"] {
        let mut app = new_app();
        app.select_tool("rectangle");
        app.ui.shortcut_sets.save_as("Mine", stored::from_value(json!({ key: "Shift+A" })), &crate::shortcut_editor::BUILTINS).unwrap();
        crate::shortcut_editor::use_active_set(&mut app);
        let ctx = ready(&mut app);
        assert_eq!(chord(&ctx, &command_of(key)), Some(own_key), "{key} shows the key");
        assert_eq!(crate::toolbar::tip(&ctx, shared), "Shared Points Tool", "{key}");
        key_frame(&mut app, &ctx, typed(Key::A, Modifiers::SHIFT, "A"));
        assert_eq!(app.session.tool_id(), key.strip_prefix("tool:").unwrap_or("rectangle"), "{key} runs");
    }
}
