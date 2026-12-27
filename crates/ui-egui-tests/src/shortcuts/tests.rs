//! Key dispatch through the whole app frame: chord → command → effect.

use egui::{Key, Modifiers};
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::tests_synthetic::key_frame;

include!("../../../ui-egui/src/tests/support/shortcuts/tests.rs");

/// The digit keys belong to the raw develop dialog's ratings and labels. With the dialog closed they do nothing, while
/// the key of one of the app's own commands that can't run still says why.
#[test]
fn the_raw_develop_rating_keys_do_nothing_while_its_dialog_is_closed() {
    let mut app = new_app();
    let ctx = ready(&mut app);
    let mut status_after = |key, mods| {
        app.ui.status.clear();
        key_frame(&mut app, &ctx, tap(key, mods));
        key_frame(&mut app, &ctx, vec![]);
        app.ui.status.clone()
    };
    for key in [Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9] {
        assert_eq!(status_after(key, Modifiers::NONE), "", "{key:?}");
    }
    assert_ne!(status_after(Key::G, cmd()), "", "Group with nothing selected says why it can't run");
}

/// [`editing_hi`] in the window of `ctx`, which a test can reuse for a new app at each step, after the frames
/// [`typing_ready`] runs.
fn editing_hi_in(ctx: &egui::Context) -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    key_frame(&mut app, ctx, vec![]);
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    edit(&mut app, 2, 2);
    idle(&mut app, ctx, 2);
    (app, id)
}

#[test]
fn rebound_layers_chord_toggles_and_plain_panel_command_reveals() {
    let mut app = new_app();
    bind(&mut app, "panel:layers", "Cmd+Alt+Shift+F7");
    let ctx = ready(&mut app);
    app.run("window.panel", json!({"panel": "layers"})).unwrap();
    let checked = |app: &VectorcraftApp| crate::menus::checked(app, "window.panel", &json!({"panel": "layers"}));
    key_frame(&mut app, &ctx, tap(Key::F7, Modifiers::NONE));
    assert_eq!(checked(&app), Some(true), "the old F7 is free");
    let chord = cmd() | Modifiers::ALT | Modifiers::SHIFT;
    key_frame(&mut app, &ctx, tap(Key::F7, chord));
    assert_eq!(checked(&app), Some(false));
    key_frame(&mut app, &ctx, tap(Key::F7, chord));
    assert_eq!(checked(&app), Some(true));
    app.run("window.panel", json!({"panel": "layers"})).unwrap();
    assert_eq!(checked(&app), Some(true), "a plain command still reveals");
}

// ---- T2: tools -----------------------------------------------------------------------------

/// A tool key chooses its tool.
#[test]
fn tool_keys_choose_their_tools() {
    for (key, mods, text, tool) in [
        (Key::P, Modifiers::NONE, "p", "pen"),
        (Key::V, Modifiers::NONE, "v", "selection"),
        (Key::A, Modifiers::NONE, "a", "directSelection"),
        (Key::A, Modifiers::SHIFT, "A", vectorcraft_tools::shared::ID),
        (Key::Equals, Modifiers::SHIFT, "+", "addAnchor"),
        (Key::Minus, Modifiers::NONE, "-", "deleteAnchor"),
    ] {
        let mut app = new_app();
        app.select_tool(if tool == "selection" { "rectangle" } else { "selection" });
        frame(&mut app, typed(key, mods, text));
        assert_eq!(app.session.tool_id(), tool, "{key:?} with {mods:?}");
    }
}

/// A tool bound to a key that types nothing, a panel and a command, and a held Cmd+= zooms on.
#[test]
fn shortcuts_run_tools_panels_and_commands() {
    let mut app = new_app();
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    bind(&mut app, "tool:pen", "F2");
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::F2, Modifiers::NONE));
    assert_eq!(app.session.tool_id(), "pen", "a tool on a key that types nothing");
    app.select_tool("selection");
    key_frame(&mut app, &ctx, tap(Key::F7, Modifiers::SHIFT));
    assert_eq!(app.ui.open_panel.as_deref(), Some("align"));
    key_frame(&mut app, &ctx, tap(Key::A, cmd()));
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 2, "Select All");
    key_frame(&mut app, &ctx, tap(Key::Equals, cmd()));
    let once = zoom(&mut app);
    let mut repeat = press(Key::Equals, cmd());
    repeat.push(egui::Event::Key { key: Key::Equals, physical_key: Some(Key::Equals), pressed: true, repeat: true, modifiers: cmd() });
    key_frame(&mut app, &ctx, repeat);
    assert!(zoom(&mut app) > once, "a key repeat zooms again");
}

/// A tool's own chord ends its session and keeps the tool chosen.
#[test]
fn the_blend_tool_shortcut_finishes_the_blend() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    for x in [0, 200] {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 40, "height": 40})).unwrap();
    }
    app.select_tool("blend");
    let click = |app: &mut VectorcraftApp, x: f64| {
        let v = app.view_info();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, x, 20.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, x, 20.0), v).unwrap();
    };
    click(&mut app, 20.0);
    assert!(app.session.tool_busy(), "the first rectangle is picked");
    let layers = app.session.active().unwrap().doc.layers.clone();
    frame(&mut app, typed(Key::P, Modifiers::NONE, "p"));
    assert_eq!(app.session.tool_id(), "blend", "the Pen's shortcut does nothing while the pick is held");
    assert!(app.session.tool_busy());
    frame(&mut app, typed(Key::W, Modifiers::NONE, "w"));
    assert_eq!(app.session.tool_id(), "blend");
    assert!(!app.session.tool_busy(), "W drops the pick");
    click(&mut app, 220.0);
    assert!(app.session.tool_busy(), "the second rectangle is a new first pick");
    assert_eq!(app.session.active().unwrap().doc.layers, layers, "no blend was made");
}

/// P pressed between clicks ends the path being drawn; the next click starts a new path.
#[test]
fn the_pen_shortcut_ends_the_path_being_drawn() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    ready(&mut app);
    app.select_tool("pen");
    let click = |app: &mut VectorcraftApp, x: f64| {
        let v = app.view_info();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, x, 100.0), v).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, x, 100.0), v).unwrap();
    };
    let anchors = |app: &VectorcraftApp, id| {
        let path = app.session.active().unwrap().doc.node(id).and_then(|n| n.path_data());
        path.map(|pd| pd.subpaths.iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>())
    };
    click(&mut app, 100.0);
    click(&mut app, 200.0);
    let first = app.session.active().unwrap().selection.objects[0];
    frame(&mut app, typed(Key::P, Modifiers::NONE, "p"));
    assert_eq!(app.session.tool_id(), "pen");
    click(&mut app, 300.0);
    assert_eq!(anchors(&app, first), Some(vec![2]), "the path keeps its two anchors");
    let second = app.session.active().unwrap().selection.objects[0];
    assert_ne!(second, first, "the click starts a new path");
    assert_eq!(anchors(&app, second), Some(vec![1]));
}

/// A Blend chord that arrives only as text (no key press) also finishes the blend.
#[test]
fn a_text_only_blend_shortcut_finishes_the_blend() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    bind(&mut app, "tool:curvature", "");
    bind(&mut app, "tool:blend", "Shift+~");
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap();
    app.select_tool("blend");
    let v = app.view_info();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 20.0, 20.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 20.0, 20.0), v).unwrap();
    assert!(app.session.tool_busy(), "the rectangle is picked");
    frame(&mut app, vec![egui::Event::ModifiersChanged(Modifiers::SHIFT), egui::Event::Text("W".into())]);
    assert!(app.session.tool_busy(), "Shift+W is another tool's shortcut and keeps the pick");
    frame(&mut app, vec![egui::Event::ModifiersChanged(Modifiers::SHIFT), egui::Event::Text("~".into())]);
    assert_eq!(app.session.tool_id(), "blend");
    assert!(!app.session.tool_busy(), "Shift+~ drops the pick");
}

/// Ctrl+` chooses the last selection tool on Windows and Linux; macOS has no default.
#[test]
fn ctrl_backtick_chooses_the_last_selection_tool() {
    let mut app = new_app();
    let mac = crate::keymap::platform().is_mac();
    app.select_tool("directSelection");
    app.select_tool("pen");
    frame(&mut app, tap(Key::Backtick, cmd()));
    assert_eq!(app.session.tool_id(), if mac { "pen" } else { "directSelection" });
}

/// Keyboard Shortcuts shows Superscript's fixed Cmd+Shift+= default even with a shape selected.
#[test]
fn keyboard_shortcuts_shows_superscript_with_a_shape_selected() {
    let mut app = app_with_a_selected_rectangle();
    ready(&mut app);
    let row = listed(&mut app, "type.superscript").into_iter().find(|(id, _)| id == "type.superscript");
    assert_eq!(row.expect("Superscript is listed").1, json!("Cmd+Shift+="));
}

/// `+` zooms in however it is typed, and `-` zooms out.
#[test]
fn plus_typed_any_way_zooms_in() {
    let cmd_shift = cmd() | Modifiers::SHIFT;
    for (key, m) in [(Key::Equals, cmd()), (Key::Equals, cmd_shift), (Key::Plus, cmd_shift), (Key::Plus, cmd())] {
        let mut app = new_app();
        let ctx = ready(&mut app);
        let before = zoom(&mut app);
        key_frame(&mut app, &ctx, tap(key, m));
        assert!(zoom(&mut app) > before, "{key:?} with {m:?} zooms in");
    }
    let mut app = new_app();
    let ctx = ready(&mut app);
    let before = zoom(&mut app);
    key_frame(&mut app, &ctx, tap(Key::Minus, cmd()));
    assert!(zoom(&mut app) < before, "Cmd+- zooms out");
}

/// F2, F3 and F4 cut, copy and paste where the platform gives the aliases, and leave edited text alone.
#[test]
fn edit_function_keys_dispatch_outside_text_editing_only() {
    if crate::keymap::platform().is_mac() {
        return;
    }
    let mut app = app_with_a_selected_rectangle();
    let shape = ids(&app)[0];
    app.session.execute("select.set", &json!({"ids": [shape]})).unwrap();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::F3, Modifiers::NONE));
    assert_eq!(app.session.clipboard.nodes.len(), 1, "F3 copies the selection");
    key_frame(&mut app, &ctx, tap(Key::F2, Modifiers::NONE));
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "F2 cuts the selection");
    key_frame(&mut app, &ctx, tap(Key::F4, Modifiers::NONE));
    assert_eq!(app.session.active().unwrap().selection.objects.len(), 1, "F4 pastes the copied object");

    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    edit(&mut app, 2, 2);
    for key in [Key::F2, Key::F3, Key::F4] {
        key_frame(&mut app, &ctx, tap(key, Modifiers::NONE));
        assert_eq!(text_and_layers(&mut app, id).0, "Hi", "{key:?} leaves edited text alone");
        assert!(app.session.tool_wants_text(), "{key:?} keeps editing");
    }
}

/// On a Mac, Cmd+Shift+] and Cmd+Shift+[ bring the object clicked on the canvas to the front and send it to the back,
/// whether the press arrives as the curly bracket Shift types or as the plain bracket (#12844).
#[test]
fn cmd_shift_brackets_arrange_the_clicked_object_on_a_mac() {
    let m = craft::keymap::Mods::CMD.to_egui(craft::keymap::Platform::Mac) | Modifiers::SHIFT;
    for (key, physical, clicked, stacked) in [
        (Key::CloseCurlyBracket, Key::CloseBracket, 0, [1, 2, 0]),
        (Key::CloseBracket, Key::CloseBracket, 0, [1, 2, 0]),
        (Key::OpenCurlyBracket, Key::OpenBracket, 2, [2, 0, 1]),
        (Key::OpenBracket, Key::OpenBracket, 2, [2, 0, 1]),
    ] {
        let mut app = new_app();
        for x in [10, 70, 130] {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 80, "width": 40, "height": 40})).unwrap();
        }
        app.session.execute("select.none", &json!({})).unwrap();
        app.select_tool("selection");
        let before = ids(&app);
        let ctx = crate::testing::ui_context();
        craft::ui::testing::windows::set_os(&ctx, craft::host::target::Os::Mac);
        idle(&mut app, &ctx, 2);

        let at = app.canvas_view().unwrap().to_screen((30.0 + 60.0 * clicked as f64, 100.0).into());
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        key_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
        key_frame(&mut app, &ctx, vec![button(true)]);
        key_frame(&mut app, &ctx, vec![button(false)]);
        idle(&mut app, &ctx, 1);
        assert_eq!(app.session.active().unwrap().selection.objects, [NodeId(before[clicked])], "the click selects the object");
        assert!(craft::ui::runtime::focus::focused_rec(&ctx).is_some(), "the click gives the canvas the keyboard");

        key_frame(&mut app, &ctx, tap_over(key, physical, m));
        idle(&mut app, &ctx, 1);
        assert_eq!(ids(&app), stacked.map(|i| before[i]), "{key:?}: {}", app.ui.status);
    }
}

/// A shortcut given to a menu item with params of its own runs the item, and the menu shows it for that item alone: the
/// Screen Mode items show no F, which steps through the modes.
#[test]
fn a_shortcut_of_an_item_with_params_runs_that_item() {
    let mut app = new_app();
    bind(&mut app, r#"view.rotate {"angle":15.0}"#, "Cmd+Alt+Shift+F9");
    frame(&mut app, tap(Key::F9, cmd() | Modifiers::ALT | Modifiers::SHIFT));
    let rotation = app.view_mut().unwrap().rotation;
    assert_eq!(rotation, 15.0, "{}", app.ui.status);
    assert_eq!(item_shortcut(&app, "view.rotate", json!({"angle": 15.0})).as_deref(), Some("Cmd+Alt+Shift+F9"));
    assert_eq!(item_shortcut(&app, "view.rotate", json!({"angle": 30.0})), None);

    let screen_mode = |label: &str| {
        let entries = crate::menus::menu_entries(&app);
        entries.iter().find(|e| e.path.last().is_some_and(|p| p == "Screen Mode") && e.label == label).map(|e| e.shortcut.clone())
    };
    assert_eq!(screen_mode("Full Screen Mode").as_deref(), Some(""));
}

/// A shortcut given to an item of Type › Size or of an Insert submenu acts at the Type tool's caret while it types.
#[test]
fn a_size_and_an_insert_key_run_while_the_type_tool_types() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    bind(&mut app, r#"text.setStyle {"size":36}"#, "Alt+K");
    bind(&mut app, r#"type.insert {"char":"section"}"#, "Alt+J");
    edit(&mut app, 4, 7);
    let ctx = typing_ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::K, Modifiers::ALT));
    assert_eq!(last_style(&mut app, id, "size"), json!(36.0), "{}", app.ui.status);
    app.session.set_tool_option("select", &json!({"start": 7, "end": 7}));
    key_frame(&mut app, &ctx, tap(Key::J, Modifiers::ALT));
    assert_eq!(text_and_layers(&mut app, id).0, "One Two\u{a7}", "{}", app.ui.status);
}

/// Cmd/Ctrl+Alt+Shift+. steps the size of the selected type by five increments, Cmd+Shift+. by one.
#[test]
fn cmd_alt_shift_period_and_comma_step_the_font_size_by_five() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two", "size": 12})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let five = cmd() | Modifiers::ALT | Modifiers::SHIFT;
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::Period, five));
    assert_eq!(last_style(&mut app, id, "size"), json!(22.0));
    key_frame(&mut app, &ctx, tap(Key::Period, cmd() | Modifiers::SHIFT));
    assert_eq!(last_style(&mut app, id, "size"), json!(24.0), "one step");
    key_frame(&mut app, &ctx, tap(Key::Comma, five));
    assert_eq!(last_style(&mut app, id, "size"), json!(14.0));
}

/// A key on Select Slices or Highlight Variable, which clear the choice when they run without a slice or a variable,
/// leaves the selected slice and the highlighted variable as they are and says why.
#[test]
fn a_key_on_a_command_that_chooses_does_not_clear_the_choice() {
    for id in ["object.slice.select", "variable.highlight"] {
        let mut app = app_with_shortcut(id, "F");
        app.session.execute("variable.define", &json!({"name": "Name", "kind": "text"})).unwrap();
        app.session.execute("variable.highlight", &json!({"variable": "Name"})).unwrap();
        app.session.execute("object.slice.create", &json!({"x": 100, "y": 100, "width": 50, "height": 50})).unwrap();
        frame(&mut app, press_f());
        let st = app.session.active().unwrap();
        assert_eq!((st.selection.slices.len(), st.variables_highlight.as_deref()), (1, Some("Name")), "{id}");
        assert_eq!(app.ui.status, format!("command `{id}` needs values, which a shortcut does not give"));
    }
}

// ---- Alt characters and typing -------------------------------------------------------------

/// The Alt chords that type a character while text is edited on Windows and Linux: the key, Shift,
/// the text the key types without Alt, and the character.
const ALT_CHARACTER_CHORDS: &[(Key, bool, &str, &str)] = &[
    (Key::Num8, false, "8", "\u{2022}"),
    (Key::G, false, "g", "\u{00A9}"),
    (Key::Semicolon, false, ";", "\u{2026}"),
    (Key::Num7, false, "7", "\u{00B6}"),
    (Key::Num6, false, "6", "\u{00A7}"),
    (Key::Num2, false, "2", "\u{2122}"),
    (Key::R, false, "r", "\u{00AE}"),
    (Key::Minus, true, "_", "\u{2014}"),
    (Key::Minus, false, "-", "\u{2013}"),
    (Key::OpenBracket, false, "[", "\u{201C}"),
    (Key::OpenBracket, true, "{", "\u{201D}"),
    (Key::OpenCurlyBracket, true, "{", "\u{201D}"),
    (Key::CloseBracket, false, "]", "\u{2018}"),
    (Key::CloseBracket, true, "}", "\u{2019}"),
    (Key::CloseCurlyBracket, true, "}", "\u{2019}"),
];

/// An Alt press of `key`, with Shift when `shift`, followed by `typed` when given.
fn alt_press(key: Key, shift: bool, typed: Option<&str>) -> Vec<egui::Event> {
    let m = if shift { Modifiers::ALT | Modifiers::SHIFT } else { Modifiers::ALT };
    let mut v = press(key, m);
    v.extend(typed.map(|t| egui::Event::Text(t.into())));
    v
}

/// Each Alt chord types its character at the caret as one undo step, with or without the key's own
/// character coming with the press, and Undo takes it out.
#[test]
fn alt_chords_type_special_characters_while_editing_text() {
    if crate::keymap::platform().is_mac() {
        return;
    }
    let mut wrong = vec![];
    // A new app for each chord, all in one window.
    let ctx = crate::testing::ui_context();
    for &(key, shift, own, character) in ALT_CHARACTER_CHORDS {
        for typed in [None, Some(own), Some(own.to_uppercase().as_str())] {
            let (mut app, id) = editing_hi_in(&ctx);
            key_frame(&mut app, &ctx, alt_press(key, shift, typed));
            let case = format!("{key:?} shift={shift} text={typed:?}");
            let text = text_and_layers(&mut app, id).0;
            if text != format!("Hi{character}") {
                wrong.push(format!("{case}: text = {text:?}"));
            } else {
                app.session.execute("edit.undo", &json!({})).unwrap();
                let undone = text_and_layers(&mut app, id).0;
                if undone != "Hi" {
                    wrong.push(format!("{case}: after Undo = {undone:?}"));
                }
            }
            // The window keeps a key held from one app to the next: the release makes the next chord a new press.
            let m = if shift { Modifiers::ALT | Modifiers::SHIFT } else { Modifiers::ALT };
            key_frame(
                &mut app,
                &ctx,
                vec![
                    egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers: m },
                    egui::Event::ModifiersChanged(Modifiers::NONE),
                ],
            );
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An Alt chord replaces the selected text, and a held chord types its character once per press.
#[test]
fn alt_chord_replaces_selected_text_and_repeats() {
    if crate::keymap::platform().is_mac() {
        return;
    }
    let (mut app, id) = editing_hi();
    app.session.set_tool_option("select", &json!({"start": 0, "end": 2}));
    let ctx = typing_ready(&mut app);
    key_frame(&mut app, &ctx, alt_press(Key::G, false, Some("g")));
    assert_eq!(text_and_layers(&mut app, id).0, "\u{00A9}");
    let mut held = alt_press(Key::Num8, false, Some("8"));
    held.push(egui::Event::Key { key: Key::Num8, physical_key: Some(Key::Num8), pressed: true, repeat: true, modifiers: Modifiers::ALT });
    held.push(egui::Event::Text("8".into()));
    key_frame(&mut app, &ctx, held);
    assert_eq!(text_and_layers(&mut app, id).0, "\u{00A9}\u{2022}\u{2022}");
}

/// Text the layout or an input method types with Alt is typed once, as it came.
#[test]
fn alt_chord_text_from_the_layout_is_typed_once() {
    let mut ime_commit = alt_press(Key::G, false, None);
    ime_commit.push(egui::Event::Ime(egui::ImeEvent::Commit("\u{011F}".into())));
    for (events, expected) in [
        (ime_commit, "Hi\u{011F}"),
        (alt_press(Key::G, false, Some("\u{00A9}")), "Hi\u{00A9}"),
        (alt_press(Key::G, false, Some("\u{011F}")), "Hi\u{011F}"),
        (alt_press(Key::Num8, false, Some("ab")), "Hiab"),
    ] {
        let (mut app, id) = editing_hi();
        frame(&mut app, events.clone());
        assert_eq!(text_and_layers(&mut app, id).0, expected, "{events:?}");
    }
}

/// Outside text editing the Alt chords type nothing.
#[test]
fn alt_chords_outside_text_editing_type_nothing() {
    for tool in ["selection", "type"] {
        let mut app = new_app();
        let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
        app.select_tool(tool);
        app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert!(!app.session.tool_wants_text(), "{tool}");
        let ctx = ready(&mut app);
        for &(key, shift, own, _) in ALT_CHARACTER_CHORDS {
            key_frame(&mut app, &ctx, alt_press(key, shift, Some(own)));
            key_frame(&mut app, &ctx, alt_press(key, shift, None));
        }
        assert_eq!(text_and_layers(&mut app, id).0, "Hi", "{tool}");
    }
}

/// On Windows and Linux only the keypad digits type an Alt code: while type is edited, Alt with keypad 0131 types `ƒ`
/// (Windows-1252), and Alt with the same top-row digits, none of which the Type tool claims, types no code.
#[test]
fn only_keypad_digits_type_an_alt_code() {
    for os in [craft::host::target::Os::Windows, craft::host::target::Os::Linux] {
        for (keypad, expected) in [(false, "Hi"), (true, "Hi\u{0192}")] {
            let (mut app, id) = editing_hi();
            let ctx = crate::testing::ui_context();
            craft::ui::testing::windows::set_os(&ctx, os);
            idle(&mut app, &ctx, 2);
            for events in alt_digits(&[0, 1, 3, 1], keypad) {
                key_frame(&mut app, &ctx, events);
            }
            idle(&mut app, &ctx, 1);
            assert_eq!(text_and_layers(&mut app, id).0, expected, "{os:?}, keypad {keypad}");
        }
    }
}

/// While type is edited on Windows and Linux, Alt with keypad 0233 types `é` even though the Type tool claims Alt+2 for
/// `™`: the keypad 2 is a digit of the code and types no `™`. Alt with the top-row 2 still types `™`.
#[test]
fn a_keypad_code_with_a_claimed_digit_types_its_character() {
    for os in [craft::host::target::Os::Windows, craft::host::target::Os::Linux] {
        for (digits, keypad, expected) in [(&[0, 2, 3, 3][..], true, "Hi\u{00E9}"), (&[2][..], false, "Hi\u{2122}")] {
            let (mut app, id) = editing_hi();
            let ctx = crate::testing::ui_context();
            craft::ui::testing::windows::set_os(&ctx, os);
            idle(&mut app, &ctx, 2);
            for events in alt_digits(digits, keypad) {
                key_frame(&mut app, &ctx, events);
            }
            idle(&mut app, &ctx, 1);
            assert_eq!(text_and_layers(&mut app, id).0, expected, "{os:?}, keypad {keypad}, digits {digits:?}");
        }
    }
}

/// Alt+P chooses the Quick Pen and is no Alt tap; a lone Alt tap then switches its action, and Alt
/// let go after a click does not.
#[test]
fn alt_p_chooses_the_quick_pen_and_an_alt_tap_switches_its_action() {
    let mut app = new_app();
    let ctx = ready(&mut app);
    let held = |app: &mut VectorcraftApp, m: Modifiers, mut events: Vec<egui::Event>| {
        events.insert(0, egui::Event::ModifiersChanged(m));
        key_frame(app, &ctx, events);
    };
    held(&mut app, Modifiers::ALT, alt_press(Key::P, false, Some("\u{3c0}")));
    assert_eq!(app.session.tool_id(), vectorcraft_tools::quickpen::ID);
    held(&mut app, Modifiers::NONE, vec![]);
    assert_eq!(app.session.tool_options()["action"], "line", "Alt+P is no tap");
    held(&mut app, Modifiers::ALT, vec![]);
    held(&mut app, Modifiers::NONE, vec![]);
    assert_eq!(app.session.tool_options()["action"], "continuousArc");
    held(&mut app, Modifiers::ALT, vec![]);
    let click =
        egui::Event::PointerButton { pos: egui::pos2(5.0, 5.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::ALT };
    held(&mut app, Modifiers::ALT, vec![click]);
    held(&mut app, Modifiers::NONE, vec![]);
    assert_eq!(app.session.tool_options()["action"], "continuousArc", "a click in between");
}

/// A Type tool command the user gives another chord runs on that chord while the tool types, and no longer on its old
/// one.
#[test]
fn a_type_command_moved_to_another_chord_runs_on_it_while_typing() {
    use vectorcraft_doc::Justify;
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let right = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.para_at(0).justify == Justify::Right,
        _ => false,
    };
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    app.run("shortcuts.set", json!({"id": "type.alignRight", "shortcut": "Cmd+Shift+F13"})).unwrap();
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::R, cmd() | Modifiers::SHIFT));
    assert!(!right(&app), "the old chord");
    key_frame(&mut app, &ctx, tap(Key::F13, cmd() | Modifiers::SHIFT));
    assert!(right(&app), "the new chord: {}", app.ui.status);
}

/// `shortcuts.set` can give a Type tool command its default back after an app command took it: it runs again while the
/// tool types.
#[test]
fn a_type_tool_command_given_its_default_back_runs_on_it_while_typing() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    app.run("shortcuts.set", json!({"id": "type.underline", "shortcut": "Alt+Up"})).unwrap();
    app.run("shortcuts.set", json!({"id": "typeEditor.step_up", "shortcut": "Alt+Up"})).unwrap();
    let leading = last_style(&mut app, id, "leading");
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::ALT));
    assert_eq!(last_style(&mut app, id, "underline"), json!(false), "{}", app.ui.status);
    assert_ne!(last_style(&mut app, id, "leading"), leading);
}

/// A shortcut given to an item of Type › Change Case changes the characters the Type tool selects, and the item shows
/// it; the other items have none of it (#14628).
#[test]
fn a_change_case_key_changes_the_characters_the_type_tool_selects() {
    let mut app = new_app();
    let id = app.session.execute("text.create", &json!({"x": 20, "y": 50, "text": "One Two"})).unwrap()["id"].as_u64().unwrap();
    let ctx = ready(&mut app);
    edit(&mut app, 4, 7);
    bind(&mut app, r#"type.changeCase {"case":"upper"}"#, "Cmd+Shift+F13");
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::F13, cmd() | Modifiers::SHIFT));
    assert_eq!(text_and_layers(&mut app, id).0, "One TWO", "{}", app.ui.status);
    assert_eq!(item_shortcut(&app, "type.changeCase", json!({"case": "upper"})).as_deref(), Some("Cmd+Shift+F13"));
    assert_eq!(item_shortcut(&app, "type.changeCase", json!({"case": "lower"})), None);

    // An Alt chord reaches a command only through the Type tool's own: a text field holds the app's back.
    bind(&mut app, r#"type.changeCase {"case":"lower"}"#, "Alt+K");
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, tap(Key::K, Modifiers::ALT));
    assert_eq!(text_and_layers(&mut app, id).0, "One two", "{}", app.ui.status);
}

#[test]
fn optional_grid_nudge_uses_the_moving_axis_and_transform_reference() {
    let mut app = new_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 12, "y": 23, "width": 12, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.run("prefs.set", json!({"values": {"gridlineEvery": 50, "gridSubdivisions": 5}})).unwrap();
    app.run("view.snapToGrid", json!({})).unwrap();
    app.ui.transform_panel.reference_point = 2;
    let bounds = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(bounds(&app).x1, 25.0, "off by default");
    app.run("prefs.set", json!({"key": "snapKeyboardNudgesToGrid", "value": true})).unwrap();
    for (key, expected) in [(Key::ArrowRight, 30.0), (Key::ArrowRight, 40.0), (Key::ArrowLeft, 30.0)] {
        key_frame(&mut app, &ctx, tap(key, Modifiers::NONE));
        assert_eq!((bounds(&app).x1, bounds(&app).y0), (expected, 23.0));
    }
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::SHIFT));
    assert_eq!(bounds(&app).x1, 40.0, "Shift keeps the keyboard increment");
    app.run("prefs.set", json!({"key": "allowSnapping", "value": false})).unwrap();
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(bounds(&app).x1, 41.0, "Allow Snapping also gates the keyboard preference");
}

#[test]
fn optional_grid_nudge_moves_a_direct_selected_anchor_without_its_neighbors() {
    let mut app = new_app();
    let id = app.session.execute("path.create", &json!({"d": "M13 23 L27 35 L41 28"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.session.execute("select.anchors", &json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    app.run("prefs.set", json!({"values": {"gridlineEvery": 50, "gridSubdivisions": 5, "snapKeyboardNudgesToGrid": true}})).unwrap();
    app.run("view.snapToGrid", json!({})).unwrap();
    let ctx = ready(&mut app);
    let anchors = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else {
            panic!("path expected");
        };
        path.subpaths[0].anchors.iter().map(|anchor| (anchor.p.x, anchor.p.y)).collect::<Vec<_>>()
    };
    key_frame(&mut app, &ctx, tap(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(anchors(&app), [(10.0, 23.0), (27.0, 35.0), (41.0, 28.0)]);
    key_frame(&mut app, &ctx, tap(Key::ArrowDown, Modifiers::NONE));
    assert_eq!(anchors(&app)[0], (10.0, 30.0));
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(anchors(&app)[0], (10.0, 23.0));
}

#[test]
fn optional_grid_nudge_steps_past_large_aligned_coordinates() {
    let mut app = new_app();
    let id = app.session.execute("path.create", &json!({"d": "M263877.686 23 L263878 35"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("directSelection");
    app.session.execute("select.anchors", &json!({"id": id, "anchors": [[0, 0]], "mode": "set"})).unwrap();
    app.run("prefs.set", json!({"values": {"gridlineEvery": 1, "gridSubdivisions": 1000, "snapKeyboardNudgesToGrid": true}})).unwrap();
    app.run("view.snapToGrid", json!({})).unwrap();
    let ctx = ready(&mut app);
    let anchor_x = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Path { path, .. } = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else {
            panic!("path expected");
        };
        path.subpaths[0].anchors[0].p.x
    };
    for (key, expected) in [(Key::ArrowRight, 263877.687), (Key::ArrowLeft, 263877.686)] {
        key_frame(&mut app, &ctx, tap(key, Modifiers::NONE));
        assert!((anchor_x(&app) - expected).abs() < 1e-9);
    }
}

/// An app with the grid at `every` points in `subdivisions` and both grid snapping options on.
fn grid_nudge_app(every: f64, subdivisions: u32) -> VectorcraftApp {
    let mut app = new_app();
    let values = json!({"gridlineEvery": every, "gridSubdivisions": subdivisions, "snapKeyboardNudgesToGrid": true});
    app.run("prefs.set", json!({ "values": values })).unwrap();
    app.run("view.snapToGrid", json!({})).unwrap();
    app.ui.transform_panel.reference_point = 0;
    app
}

/// A closed 10-point square path with its top-left corner at (10, 10) and no stroke.
fn unstroked_square(app: &mut VectorcraftApp) -> u64 {
    let id = app.session.execute("path.create", &json!({"d": "M10 10 L20 10 L20 20 L10 20 Z"})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    id
}

fn sides(app: &VectorcraftApp, id: u64) -> (f64, f64) {
    let bounds = app.session.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap();
    (bounds.x0, bounds.x1)
}

#[test]
fn optional_grid_nudge_moves_pixel_aligned_art_on_a_grid_finer_than_a_pixel() {
    let mut app = grid_nudge_app(1.0, 10);
    let id = unstroked_square(&mut app);
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    app.select_tool("selection");
    let ctx = ready(&mut app);
    for (key, expected) in [(Key::ArrowRight, (11.0, 21.0)), (Key::ArrowRight, (12.0, 22.0)), (Key::ArrowLeft, (11.0, 21.0))] {
        key_frame(&mut app, &ctx, tap(key, Modifiers::NONE));
        assert_eq!(sides(&app, id), expected);
    }
}

#[test]
fn optional_grid_nudge_takes_pixel_aligned_art_in_a_group_along() {
    let mut app = grid_nudge_app(1.0, 10);
    let id = unstroked_square(&mut app);
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    // The plain path in the group could move by any step.
    let plain = app.session.execute("path.create", &json!({"d": "M10 40 L20 47"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id, plain]})).unwrap();
    app.run("object.group", json!({})).unwrap();
    let ctx = ready(&mut app);
    // Half a point is enough to the left, where a tie goes to the pixel below, and not to the right.
    for (key, aligned, other) in [(Key::ArrowLeft, 9.0, 9.5), (Key::ArrowRight, 10.0, 10.1)] {
        key_frame(&mut app, &ctx, tap(key, Modifiers::NONE));
        assert_eq!(sides(&app, id).0, aligned);
        assert!((sides(&app, plain).0 - other).abs() < 1e-9, "{:?}", sides(&app, plain));
    }
}

#[test]
fn optional_grid_nudge_takes_pixel_aligned_art_of_a_linked_mask_along() {
    let mut app = grid_nudge_app(1.0, 10);
    let masked = app.session.execute("path.create", &json!({"d": "M10 10 L20 17"})).unwrap()["id"].as_u64().unwrap();
    let mask = unstroked_square(&mut app);
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [masked, mask]})).unwrap();
    app.session.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [masked]})).unwrap();
    let mask_left = |app: &VectorcraftApp| {
        let doc = &app.session.active().unwrap().doc;
        doc.node(NodeId(masked)).unwrap().extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap().x0
    };
    assert_eq!(mask_left(&app), 10.0);
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(mask_left(&app), 11.0, "the mask leaves with the path it masks");
    assert!((sides(&app, masked).0 - 10.6).abs() < 1e-9, "{:?}", sides(&app, masked));
}

#[test]
fn optional_grid_nudge_moves_pixel_aligned_anchors_on_a_grid_finer_than_a_pixel() {
    let mut app = grid_nudge_app(1.0, 10);
    let id = unstroked_square(&mut app);
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    app.select_tool("directSelection");
    app.session.execute("select.anchors", &json!({"id": id, "anchors": [[0, 1], [0, 2]], "mode": "set"})).unwrap();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(sides(&app, id), (10.0, 21.0), "the right side moves and the left one stays");
}

#[test]
fn optional_grid_nudge_passes_a_gridline_that_pixel_alignment_cannot_reach() {
    let mut app = grid_nudge_app(72.0, 8);
    // Gridlines are 9 points apart and the center is at 35.5: half a point does not move the path to the one at 36.
    let id = app.session.execute("path.create", &json!({"d": "M30 10 L41 10 L41 20 L30 20 Z"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    app.ui.transform_panel.reference_point = 4;
    let ctx = ready(&mut app);
    for expected in [(39.0, 50.0), (48.0, 59.0)] {
        key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
        assert_eq!(sides(&app, id), expected);
    }
}

#[test]
fn optional_grid_nudge_keeps_the_fine_grid_for_art_that_pixel_alignment_does_not_hold() {
    let mut app = grid_nudge_app(1.0, 10);
    // Without a horizontal or vertical segment, a pixel-aligned path has nothing to snap.
    let id = app.session.execute("path.create", &json!({"d": "M10 10 L20 17"})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    app.session.execute("object.setPixelAligned", &json!({"on": true})).unwrap();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    let moved = sides(&app, id);
    assert!((moved.0 - 10.1).abs() < 1e-9, "moves to the next gridline: {moved:?}");
    for bad in [json!(null), json!([1]), json!("1")] {
        assert!(app.session.execute("object.nudge", &json!({"dx": 1, "gridDelta": bad})).is_err(), "{bad} is no displacement");
        assert_eq!(sides(&app, id), moved);
    }
}

/// #5258: Ctrl/Cmd+arrow nudges the selection by a tenth of the keyboard increment, and Shift+Ctrl/Cmd+arrow by one
/// increment, one undo step each.
#[test]
fn command_arrows_nudge_by_a_tenth_of_the_keyboard_increment() {
    let mut app = new_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let x0 = |app: &VectorcraftApp| app.session.active().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0;
    let ctx = ready(&mut app);
    let before = undo_len(&app);
    for (m, x, n) in [(cmd(), 20.1, 1), (cmd() | Modifiers::SHIFT, 21.1, 2), (Modifiers::NONE, 22.1, 3)] {
        key_frame(&mut app, &ctx, tap(Key::ArrowRight, m));
        assert!((x0(&app) - x).abs() < 1e-9, "{m:?}: {}", x0(&app));
        assert_eq!(undo_len(&app), before + n, "{m:?}");
    }
}

#[test]
fn enclosing_lasso_escape_cancels_and_q_returns_to_anchor_lasso() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.select_tool(vectorcraft_tools::addons::enclosing_lasso::ID);
    let view = app.view_info();
    let ctx = ready(&mut app);
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 90.0, 90.0), view).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 210.0, 90.0), view).unwrap();
    assert!(app.session.tool_busy());
    key_frame(&mut app, &ctx, tap(Key::Escape, Modifiers::NONE));
    assert!(!app.session.tool_busy());
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 90.0, 210.0), view).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![NodeId(id)]);
    key_frame(&mut app, &ctx, typed(Key::Q, Modifiers::NONE, "q"));
    assert_eq!(app.session.tool_id(), "lasso");
}

/// Typed `[` and `]` size the Blob Brush and the Eraser, and leave the stroke weight alone.
#[test]
fn brackets_size_the_blob_brush_and_the_eraser() {
    let mut app = new_app();
    app.session.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let size = |app: &mut VectorcraftApp| app.session.tool_options()["size"].as_f64().unwrap();
    let text = |t: &str| egui::Event::Text(t.into());
    let ctx = ready(&mut app);
    for tool in ["blobBrush", "eraser"] {
        app.select_tool(tool);
        // The tool takes its keys from the first frame that shows it.
        key_frame(&mut app, &ctx, vec![]);
        let before = size(&mut app);
        key_frame(&mut app, &ctx, vec![text("]")]);
        key_frame(&mut app, &ctx, vec![text("]")]);
        assert_eq!(size(&mut app), before + 2.0, "{tool}");
        // Option-8 types `[` on a Turkish Mac keyboard, so the step runs on a macOS shell.
        let mac = crate::testing::ui_context();
        craft::ui::testing::windows::set_os(&mac, craft::host::target::Os::Mac);
        key_frame(&mut app, &mac, vec![]);
        let option_8 = egui::Event::Key { key: Key::Num8, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT };
        key_frame(&mut app, &mac, vec![option_8, text("[")]);
        assert_eq!(size(&mut app), before + 1.0, "{tool}: a bracket typed with Option");
    }
    assert_eq!(app.session.paint.stroke_width, 3.0, "the stroke weight stays");
    app.select_tool("rectangle");
    key_frame(&mut app, &ctx, vec![text("[")]);
    assert_eq!(app.session.paint.stroke_width, 3.0);
}

/// A typed `[` reaches the Quick Pen while a press drags a sharp-corner arc.
#[test]
fn brackets_size_the_quick_pen_arc_being_dragged() {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    app.select_tool(vectorcraft_tools::quickpen::ID);
    app.session.set_tool_option_cmd(&json!({"tool": "quickPen", "key": "action", "value": "sharpArc"})).unwrap();
    let v = vectorcraft_engine::ViewInfo { smart_guides: false, ..Default::default() };
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 150.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Up, 100.0, 150.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Down, 180.0, 150.0), v).unwrap();
    app.session.pointer(&PointerEvent::new(PointerKind::Drag, 190.0, 150.0), v).unwrap();
    assert!(app.session.tool_busy());
    let points = |app: &VectorcraftApp| {
        let mut v = vec![];
        app.session.doc().unwrap().doc.walk(|n| {
            if let Some(pd) = n.path_data() {
                v.extend(pd.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)));
            }
        });
        v
    };
    let before = points(&app);
    assert_eq!(before.len(), 3, "the arc being dragged is drawn");
    frame(&mut app, vec![egui::Event::Text("[".into())]);
    assert_eq!(app.session.tool_options()["turn"], 165.0);
    let after = points(&app);
    assert_eq!(after.len(), 3);
    assert_ne!(after[1], before[1], "the arc being dragged is drawn again with the new size");
}

/// With the Live Paint Bucket a plain Right picks the next swatch; Alt+Right and Shift+Right do not.
#[test]
fn live_paint_bucket_takes_only_plain_arrows_for_swatches() {
    let mut app = new_app();
    let rect = app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [rect]})).unwrap();
    let first = vectorcraft_tools::builder::color_swatches(&app.session.active().unwrap().doc)[0].name.clone();
    app.session.execute("paint.setFill", &json!({"swatch": first, "ids": []})).unwrap();
    app.select_tool("livePaintBucket");
    let fill = app.session.paint.fill.clone();
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::ALT));
    assert_eq!(app.session.paint.fill, fill, "Alt+Right picks no swatch");
    assert_ne!(app.session.active().unwrap().selection.objects.as_slice(), [NodeId(rect)], "Alt+Right copies and nudges the selection");
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::SHIFT));
    assert_eq!(app.session.paint.fill, fill, "Shift+Right picks no swatch");
    key_frame(&mut app, &ctx, tap(Key::ArrowRight, Modifiers::NONE));
    assert_ne!(app.session.paint.fill, fill, "a plain Right picks the next swatch");
}

/// Up steps the corner kind only while a corner widget is pressed; otherwise the window nudges.
#[test]
fn a_plain_up_nudges_unless_a_corner_widget_is_pressed() {
    use craft_geom::shapes::CornerKind;
    use vectorcraft_doc::{LiveShape, NodeKind};
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    let id =
        NodeId(app.session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 120, "height": 80})).unwrap()["id"].as_u64().unwrap());
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let state = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        let b = st.doc.bounds_of(&[id], false).unwrap();
        let NodeKind::Path { live: Some(l), .. } = &st.doc.node(id).unwrap().kind else { panic!("not live") };
        let LiveShape::Rectangle { kinds, .. } = &**l else { panic!("not a rectangle") };
        ((b.x0, b.y0), kinds[0])
    };
    let ctx = ready(&mut app);
    let ((x, y), kind) = state(&app);
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::NONE));
    let ((x1, y1), kind1) = state(&app);
    assert_eq!(x1, x, "no sideways move");
    assert!((y1 - y).abs() > 0.5, "a plain Up nudges the rectangle: {y} → {y1}");
    assert_eq!(kind1, kind, "and leaves its corners alone");
    let view = app.view_info();
    let st = app.session.active().unwrap();
    let w = vectorcraft_tools::corners::CornerWidgets::showing(&st.doc, &st.selection, view.zoom, false, true, 180.0).expect("corner widgets show");
    let at = w.visible().next().expect("a widget");
    app.session.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), view).unwrap();
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::NONE));
    app.session.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), view).unwrap();
    let ((x2, y2), kind2) = state(&app);
    assert_eq!((x2, y2), (x1, y1), "no nudge while the widget is pressed");
    assert_eq!(kind2, CornerKind::InvertedRound, "Up stepped the kind");
}

/// While a blend widget is pressed, an arrow steps its value by one and Shift with an arrow by ten.
#[test]
fn shift_arrows_step_a_pressed_blend_widget_by_ten() {
    use vectorcraft_doc::NodeKind;
    use vectorcraft_tools::blendwidget::BlendWidget;
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let mut app = new_app();
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.session.execute("shape.rectangle", &json!({"x": x, "y": 90, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 30.0), rect(&mut app, 150.0));
    app.session.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let id = NodeId(app.session.execute("object.blend.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    app.select_tool("selection");
    app.session.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let shift = |app: &VectorcraftApp| {
        let NodeKind::Blend { spec, .. } = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("not a blend") };
        spec.color_shift
    };
    let view = app.view_info();
    let ctx = ready(&mut app);
    let st = app.session.active().unwrap();
    let at = BlendWidget::of(&st.doc, &st.selection, view.zoom, craft_geom::Vec2::new(0.0, -1.0))[0].at;
    app.session.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), view).unwrap();
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::SHIFT));
    assert_eq!(shift(&app), 10.0, "Shift+Up steps by ten");
    key_frame(&mut app, &ctx, tap(Key::ArrowUp, Modifiers::NONE));
    assert_eq!(shift(&app), 11.0, "Up steps by one");
    app.session.pointer(&PointerEvent::new(PointerKind::Up, at.x, at.y), view).unwrap();
    assert_eq!(shift(&app), 11.0);
}

/// A key with a hold binding beats `holdToolKeys`: it starts no held tool.
#[test]
fn a_hold_shortcut_takes_a_tool_key_from_hold_tool_keys() {
    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.hold_shortcuts = true;
    // PLAN: assumed the `holdToolKeys` setting is `app.session.prefs.hold_tool_keys`.
    app.session.prefs.hold_tool_keys = true;
    app.select_tool("selection");
    bind(&mut app, "select.none", "Hold P");
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, press(Key::P, Modifiers::NONE));
    idle(&mut app, &ctx, HOLD_FRAMES);
    assert_ne!(app.session.tool_id(), "pen", "the hold binding took the key");
    assert!(app.session.active().unwrap().selection.objects.is_empty(), "and ran its command");
}

/// A tool key with no hold binding still starts a held tool.
#[test]
fn other_tool_keys_keep_hold_tool_keys() {
    let mut app = app_with_a_selected_rectangle();
    app.session.prefs.hold_shortcuts = true;
    app.session.prefs.hold_tool_keys = true;
    app.select_tool("selection");
    let ctx = ready(&mut app);
    key_frame(&mut app, &ctx, press(Key::P, Modifiers::NONE));
    idle(&mut app, &ctx, HOLD_FRAMES);
    assert_eq!(app.session.tool_id(), "pen", "held: the tool is chosen");
    key_frame(
        &mut app,
        &ctx,
        vec![egui::Event::Key { key: Key::P, physical_key: Some(Key::P), pressed: false, repeat: false, modifiers: Modifiers::NONE }],
    );
    assert_eq!(app.session.tool_id(), "selection", "let go: the held tool ends");
}

// ---- The app's Enter and Escape decisions --------------------------------------------------

/// Escape while an opacity mask is edited leaves mask editing.
#[test]
fn escape_while_an_opacity_mask_is_edited_leaves_mask_editing() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let obj = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let m = app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [obj, m]})).unwrap();
    app.session.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    app.session.execute("transparency.editOpacityMask", &json!({})).unwrap();
    app.select_tool("selection");
    frame(&mut app, press(Key::Escape, Modifiers::NONE));
    let st = app.session.active().unwrap();
    assert!(st.doc.mask_edit.is_none() && st.isolation.is_none(), "Escape leaves mask editing");
    assert_eq!(st.doc.layers.len(), 1, "the editing layer is removed");
    assert_eq!(st.selection.objects, vec![NodeId(obj)]);
}

// ---- Clipboard -----------------------------------------------------------------------------

/// The text a frame copied to the system clipboard (egui's CopyText output command).
fn copied(out: &egui::FullOutput) -> Option<String> {
    out.platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    })
}

/// [`key_frame`] with the frame's output.
fn output_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let time = ctx.input(|i| i.time) + 0.05;
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    crate::testing::app_frame(app, ctx, egui::RawInput { screen_rect, focused: true, time: Some(time), events, ..Default::default() })
}

#[test]
fn copy_and_paste_events_use_the_system_clipboard() {
    let mut app = new_app();
    let id = app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let ctx = ready(&mut app);
    let count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
    // Copy publishes SVG to the system clipboard (egui's CopyText output command): the Copy the event fired runs as
    // the next frame begins, and that frame hands the text over.
    let svg =
        [vec![egui::Event::Copy], vec![]].into_iter().find_map(|events| copied(&output_frame(&mut app, &ctx, events))).expect("copy publishes SVG");
    assert!(svg.contains("<svg"));
    // The copy is handed to egui once: no second command follows.
    assert!(copied(&output_frame(&mut app, &ctx, vec![])).is_none());
    // A paste event is the paste chord; its text is on the clipboard service, as the web shell offers it there.
    let paste = |app: &mut VectorcraftApp, text: &str| {
        app.clipboard.offer_paste(vec![craft::platform::clipboard::Flavor::text(text)]);
        key_frame(app, &ctx, vec![egui::Event::Paste(text.into())]);
    };
    // Pasting our own SVG back uses the internal clipboard; foreign SVG replaces it.
    paste(&mut app, &svg);
    assert_eq!(count(&app), 2);
    let foreign = r##"<svg xmlns="http://www.w3.org/2000/svg"><circle cx="5" cy="5" r="5"/><circle cx="20" cy="5" r="5"/><circle cx="35" cy="5" r="5"/></svg>"##;
    paste(&mut app, foreign);
    assert_eq!(count(&app), 5);
    // Plain text is not art: nothing is pasted from it (the internal clipboard is reused).
    paste(&mut app, "hello");
    assert_eq!(count(&app), 8);
}
