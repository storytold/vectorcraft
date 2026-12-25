//! Perspective Grid dialogs: Define Grid, the presets manager and the tool options.

use craft::ui::contract::Role;
use craft::ui::dialog::{DialogHost, HeldOk, dialog_id};
use egui::{Event, Key, Modifiers, PointerButton};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::distort::perspective::{GridDefinition, PerspectiveGrid};

use super::perspective_grid::GridDialog;
use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// One whole app frame, then the pump of the dialogs, which takes the answers the dialogs filed.
fn frame(app: &mut VectorcraftApp) {
    let ctx = window(app);
    crate::tests::synthetic::key_frame(app, &ctx, vec![]);
    super::host::pump(app, &ctx);
}

fn window(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("the test app has a window context")
}

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the test app has a window").with(f)
}

/// The kind of the dialog on top.
fn kind(app: &VectorcraftApp) -> Option<String> {
    host(app, |h| h.open_dialogs().pop().and_then(|d| d.key))
}

/// A field of the dialog on top.
fn field(app: &VectorcraftApp, k: &str) -> Value {
    host(app, |h| h.open_dialogs().pop().and_then(|d| d.fields).and_then(|f| f.get(k).cloned())).unwrap_or_default()
}

/// Sets a field of the dialog on top, as a script does.
fn set(app: &mut VectorcraftApp, k: &str, v: Value) -> Result<(), String> {
    let ctx = window(app);
    host(app, |h| {
        let id = h.open_dialogs().pop().ok_or("no dialog is open")?.id;
        h.set_json_field(&ctx, id, k, v)
    })
}

/// OK on the dialog on top: files its answer, which the pump runs and a later pass closes the dialog with.
fn ok(app: &mut VectorcraftApp) {
    let ctx = window(app);
    host(app, |h| {
        let id = h.open_dialogs().pop().expect("a dialog is open").id;
        h.confirm_by_id(&ctx, id)
    });
    frame(app);
    frame(app);
}

fn grid(app: &VectorcraftApp) -> PerspectiveGrid {
    PerspectiveGrid::effective(&app.session.active().unwrap().doc)
}

#[test]
fn define_grid_opens_on_the_grid_and_applies_its_fields() {
    let mut app = app();
    app.run("perspective.grid.preset", json!({"kind": 3})).unwrap();
    let g = grid(&app);
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    assert_eq!(field(&app, "kind"), json!(3), "prefilled from the grid, not a fixed type");
    assert!((field(&app, "gridline").as_f64().unwrap() - g.cell).abs() < 1e-9);
    frame(&mut app);
    // A new unit converts the lengths shown.
    set(&mut app, "units", json!("inches")).unwrap();
    frame(&mut app);
    assert!((field(&app, "gridline").as_f64().unwrap() - g.cell / 72.0).abs() < 1e-9);
    // OK with nothing changed leaves the grid as it was.
    ok(&mut app);
    assert_eq!(kind(&app), None);
    assert_eq!((grid(&app).cell, grid(&app).vp_left, grid(&app).kind), (g.cell, g.vp_left, 3));
    // A new viewing angle and colour apply in one undo step.
    let undo = app.session.active().unwrap().history.undo.len();
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "angle", json!(30)).unwrap();
    set(&mut app, "rightColor", json!("#112233")).unwrap();
    frame(&mut app);
    ok(&mut app);
    let n = grid(&app);
    assert!((n.viewing_angle() - 30.0).abs() < 1e-9);
    assert_eq!(n.right_color.hex(), "#112233");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    // A refused value leaves the dialog open and the grid as it was.
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    let distance = field(&app, "distance");
    assert!(set(&mut app, "distance", json!(-5)).is_err());
    assert_eq!(field(&app, "distance"), distance);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    // OK on what is left defines the grid as it was.
    ok(&mut app);
    assert_eq!((grid(&app).cell, grid(&app).viewing_angle()), (n.cell, n.viewing_angle()));
}

#[test]
fn define_grid_applies_only_to_the_document_where_it_opened() {
    let mut app = app();
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let destination = app.session.active().unwrap();
    let destination_uid = destination.uid;
    let destination_undo = destination.history.undo.len();
    let destination_grid = grid(&app);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let source_uid = app.session.active().unwrap().uid;
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "rightColor", json!("#112233")).unwrap();
    let ctx = window(&app);
    let id = dialog_id(super::perspective_grid::KIND);
    host(&app, |h| {
        assert!(!h.confirm_by_id(&ctx, id));
        assert_eq!(h.held_state(id), Some(HeldOk::Waiting));
    });

    app.run("document.activate", json!({"index": 1})).unwrap();
    super::perspective_grid::pump(&mut app, &ctx);
    assert_eq!(app.session.active().unwrap().uid, destination_uid);
    assert_eq!(grid(&app), destination_grid, "the first document's draft leaves the active grid alone");
    assert_eq!(app.session.active().unwrap().history.undo.len(), destination_undo);
    assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source_uid);
    ok(&mut app);
    assert_eq!(kind(&app), None);
    assert_eq!(grid(&app).right_color.hex(), "#112233");
}

#[test]
fn define_grid_requires_a_fresh_opening_after_native_revert() {
    let mut app = app();
    let dir = vectorcraft_testkit::TempDir::new("define-grid-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("perspective.grid.define", json!({"rightColor": "#123456"})).unwrap();
    app.run("file.saveAs", json!({"path": dir.join("Grid.vectorcraft")})).unwrap();
    app.run("perspective.grid.define", json!({"rightColor": "#765432"})).unwrap();
    let source = app.session.active().unwrap();
    let (uid, reverts) = (source.uid, source.reverts);
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "rightColor", json!("#abcdef")).unwrap();

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let restored = app.session.active().unwrap();
    assert_eq!((restored.uid, restored.reverts), (uid, reverts + 1));
    let undo = restored.history.undo.len();
    ok(&mut app);
    assert_eq!(grid(&app).right_color.hex(), "#123456");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    let id = dialog_id(super::perspective_grid::KIND);
    assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));

    let ctx = window(&app);
    assert!(host(&app, |h| h.cancel_by_id(&ctx, id)));
    frame(&mut app);
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "rightColor", json!("#abcdef")).unwrap();
    ok(&mut app);
    assert_eq!(grid(&app).right_color.hex(), "#abcdef");
}

#[test]
fn define_grid_loads_and_saves_presets() {
    let mut app = app();
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!("[2P-Normal View]"));
    // Choosing a preset keeps its name while the fields are its; a changed field makes the fields [Custom].
    set(&mut app, "angle", json!(20)).unwrap();
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!(""));
    // Save Preset… asks for a name; OK saves the fields and comes back to Define Grid on it.
    let id = dialog_id(super::perspective_grid::KIND);
    host(&app, |h| h.get_mut_by_id::<GridDialog>(id).expect("Define Grid is open").start_save());
    set(&mut app, "name", json!("Shallow")).unwrap();
    frame(&mut app);
    ok(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    assert_eq!(field(&app, "name"), json!("Shallow"));
    assert_eq!(app.session.prefs.perspective_presets[0].angle, 20.0);
    assert_eq!(host(&app, |h| h.held_state(id)), None, "back in Define Grid, nothing is held");
    // The fields are the saved preset's, and OK now names the grid.
    frame(&mut app);
    assert_eq!(field(&app, "name"), json!("Shallow"), "the fields are the saved preset's");
    ok(&mut app);
    assert_eq!(grid(&app).name, "Shallow");
    assert_eq!(app.session.prefs.perspective_presets.len(), 1, "Define Grid saves no preset");
    // View › Perspective Grid › Save Grid as Preset…: the grid under a new name.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    assert_eq!(field(&app, "name"), json!("Perspective Preset 1"));
    frame(&mut app);
    ok(&mut app);
    assert_eq!(kind(&app), None);
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
    // A name the presets cannot take is refused: the dialog stays, and says why.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    set(&mut app, "name", json!("[2P-Normal View]")).unwrap();
    let id = dialog_id(super::perspective_grid::KIND);
    ok(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND));
    assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
}

/// Enter pressed in the field that has the focus, then the passes that run the filed answer and close the dialog.
fn enter(app: &mut VectorcraftApp) {
    let ctx = window(app);
    let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
    crate::tests::synthetic::key_frame(app, &ctx, vec![key(true)]);
    crate::tests::synthetic::key_frame(app, &ctx, vec![key(false)]);
    frame(app);
    frame(app);
}

/// Define Grid's Type, Units and Scale: an entry highlighted with the arrow keys changes no field, Escape closes the
/// list with the dialog open and its fields as they were, and Enter applies the entry.
#[test]
fn a_highlighted_define_grid_choice_applies_only_once_it_is_chosen() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    panel.frame();
    let fields = |panel: &Panel| host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields));
    for name in ["Type:", "Units:", "Scale:"] {
        let before = fields(&panel);
        panel.click_role(name, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(fields(&panel), before, "a highlighted {name} entry changes no field");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(kind(&panel.app()).as_deref(), Some(super::perspective_grid::KIND), "Escape closes the list, not the dialog");
        assert_eq!(fields(&panel), before, "Escape leaves the fields as they were");
        panel.click_role(name, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        assert_eq!(kind(&panel.app()).as_deref(), Some(super::perspective_grid::KIND), "Enter in the list keeps the dialog open");
        assert_ne!(fields(&panel), before, "Enter applies the {name} entry");
    }
}

/// In a translated interface Define Grid's Units menu shows the units in that language.
#[test]
fn define_grid_shows_its_units_in_the_interface_language() {
    use crate::i18n::LangExt as _;
    let pt = crate::i18n::Lang::from_code("pt-br").expect("pt-br registered");
    let millimeters = crate::i18n::tr(pt, "Millimeters");
    assert_ne!(millimeters, "Millimeters", "pt-br translates Millimeters");
    crate::i18n::set_current(pt);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "units", json!("millimeters")).unwrap();
    panel.frame();
    panel.frame();
    let shown = (panel.shows_value(millimeters), panel.shows_value("Millimeters"));
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(shown, (true, false), "{:?}", panel.values());
}

/// Leaving a Define Grid number field on text that is not a number cancels the typing, and the field goes back to the
/// value it had before it.
#[test]
fn a_canceled_define_grid_number_edit_restores_the_value_before_it() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 3})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "scale", json!([1, 3])).unwrap();
    panel.frame();
    let fields = |panel: &Panel| host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields));
    for name in ["Artboard:", "Real World:", "Gridline every:", "Viewing Angle:", "Viewing Distance:", "Horizon Height:", "X:", "Y:"] {
        let before = fields(&panel);
        panel.click_role(name, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        assert_ne!(fields(&panel), before, "typing into {name} proposes a value");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(kind(&panel.app()).as_deref(), Some(super::perspective_grid::KIND), "leaving {name} keeps the dialog open");
        assert_eq!(fields(&panel), before, "leaving {name} on text that is not a number restores its value");
    }
}

/// An assistive blank replacement commits in one pass. Required grid numbers must restore the
/// value from before typing, just as they do when a keyboard edit is canceled.
#[test]
fn a_blank_define_grid_accessible_edit_restores_required_numbers() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    app.run("perspective.grid.preset", json!({"kind": 3})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "scale", json!([1, 3])).unwrap();
    panel.frame();
    let fields = |panel: &Panel| host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields));
    for name in ["Gridline every:", "Viewing Angle:", "Viewing Distance:", "Horizon Height:", "X:", "Y:"] {
        let before = fields(&panel);
        let displayed = panel.value_role(name, Role::SPIN_BUTTON).expect("the spinner reports a value");
        panel.click_role(name, Role::SPIN_BUTTON);
        let focused = panel.value_role(name, Role::SPIN_BUTTON).expect("the focused spinner reports a value");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        assert_ne!(fields(&panel), before, "typing into {name} proposes a value");
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::SetValue,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: panel.node_role(name, Role::SPIN_BUTTON),
            data: Some(egui::accesskit::ActionData::Value("".into())),
        };
        panel.frame_with(vec![Event::AccessKitActionRequest(request)]);
        assert_eq!(fields(&panel), before, "a blank accessible replacement restores {name}");
        // The shared text editor may publish the rejected draft in the input pass. The
        // restored value must be painted by the next requested frame without another action.
        if panel.value_role(name, Role::SPIN_BUTTON).as_deref() != Some(focused.as_str()) {
            assert!(panel.next_frame_asked(), "restoring {name} requests its next frame");
            panel.frame();
        }
        assert_eq!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some(focused.as_str()), "the restored {name} is displayed");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(fields(&panel), before, "leaving {name} after the blank replacement keeps the original value");
        assert_eq!(panel.value_role(name, Role::SPIN_BUTTON).as_deref(), Some(displayed.as_str()), "leaving {name} displays its original value");
    }
}

/// A script may update the ratio while a person is typing in the Custom row. The same field
/// keeps its caret and continues from the script's value.
#[test]
fn a_scripted_scale_keeps_the_focused_custom_ratio_field() {
    let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "scale", json!([3, 7])).unwrap();
    panel.frame();

    let real_world = "Real World:";
    panel.click_role(real_world, Role::SPIN_BUTTON);
    panel.key(Key::End, Modifiers::NONE);
    assert!(panel.focused_role(real_world, Role::SPIN_BUTTON));
    set(&mut panel.app(), "scale", json!([1, 2])).unwrap();
    panel.frame();
    assert_eq!(field(&panel.app(), "scale"), json!([1.0, 2.0]));
    assert!(panel.shows(real_world), "the script's named ratio leaves the active editor visible");
    assert!(panel.focused_role(real_world, Role::SPIN_BUTTON));
    assert_eq!(panel.value_role(real_world, Role::SPIN_BUTTON).as_deref(), Some("2"));

    panel.type_text("5");
    assert_eq!(field(&panel.app(), "scale"), json!([1.0, 25.0]), "typing continues from the script's value");
    panel.click_role("Scale:", Role::COMBO_BOX);
    panel.key(Key::Home, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    assert_eq!(field(&panel.app(), "scale"), json!([1.0, 1.0]));
    assert!(!panel.shows(real_world), "a deliberately chosen named scale closes the ratio row");
}

/// A script's scale that leaves the focused field's number as it was keeps the field's caret, so typing continues after
/// the number.
#[test]
fn a_scripted_scale_keeps_the_caret_in_a_field_whose_number_stays() {
    for scripted in [[1.0, 2.0], [5.0, 2.0], [3.0, 2.0]] {
        let mut panel = scale_panel();
        set(&mut panel.app(), "scale", json!([3, 2])).unwrap();
        panel.frame();
        panel.click_role("Real World:", Role::SPIN_BUTTON);
        panel.key(Key::End, Modifiers::NONE);
        set(&mut panel.app(), "scale", json!(scripted)).unwrap();
        panel.type_text("5");
        assert_eq!(scale(&panel), json!([scripted[0], 25.0]), "typing continues from the number after {scripted:?}");
    }
}

/// A script's scale replaces a number that one frame typed into Real World, and the caret stays after the script's number.
#[test]
fn a_scripted_scale_replaces_a_number_typed_in_the_frame_before_it() {
    for (typed, scripted, continued) in [("7.0", 7.0, 75.0), ("7", 1.0, 15.0), ("4", 4.0, 45.0)] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        panel.click_role("Real World:", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.frame_with(vec![egui::Event::Text(typed.to_owned())]);
        assert_eq!(scale(&panel), json!([1.0, typed.parse::<f64>().unwrap()]));
        set(&mut panel.app(), "scale", json!([1.0, scripted])).unwrap();
        panel.type_text("5");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(scale(&panel), json!([1.0, continued]), "{typed} typed, then {scripted} set by a script");
    }
}

/// In each Define Grid section the labels share one column, so every control starts at the same x whatever the length
/// of its own label.
#[test]
fn define_grid_controls_start_at_one_left_edge_in_each_section() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    panel.frame();
    let settings = [
        ("Type:", Role::COMBO_BOX),
        ("Units:", Role::COMBO_BOX),
        ("Scale:", Role::COMBO_BOX),
        ("Gridline every:", Role::SPIN_BUTTON),
        ("Viewing Angle:", Role::SPIN_BUTTON),
        ("Viewing Distance:", Role::SPIN_BUTTON),
        ("Horizon Height:", Role::SPIN_BUTTON),
    ];
    let colors = [("Left Grid:", Role::COLOR_WELL), ("Right Grid:", Role::COLOR_WELL), ("Horizontal Grid:", Role::COLOR_WELL)];
    for section in [&settings[..], &colors[..]] {
        let lefts: Vec<(&str, f32)> = section.iter().map(|(name, role)| (*name, panel.rect_role(name, *role).left())).collect();
        let (first, x) = lefts[0];
        for (name, left) in &lefts {
            assert!((left - x).abs() < 0.5, "{name} starts at x {left}, {first} at x {x}");
        }
    }
}

/// Define Grid open on a new document's grid, at 1:1, over the saved presets "Half" (1:2) and "Two to Three" (2:3).
fn scale_panel() -> Panel {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
    for (name, scale) in [("Half", [1, 2]), ("Two to Three", [2, 3])] {
        app.run("perspective.presets.save", json!({"name": name, "scale": scale})).unwrap();
    }
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1280.0, 1100.0));
    panel.app().run("ui.perspectiveGridDialog", json!({})).unwrap();
    panel.frame();
    panel
}

/// Chooses `entry` from the Scale menu.
fn choose_scale(panel: &mut Panel, entry: &str) {
    panel.click_role("Scale:", Role::COMBO_BOX);
    panel.click_role(entry, Role::LIST_BOX_OPTION);
    panel.frame();
}

/// Chooses the preset `name` from the Preset menu.
fn choose_preset(panel: &mut Panel, name: &str) {
    panel.click_role("Preset:", Role::COMBO_BOX);
    panel.click(name);
    panel.frame();
}

/// Replaces the text of the scale field `name` with `text` and leaves the field focused.
fn type_scale(panel: &mut Panel, name: &str, text: &str) {
    panel.click_role(name, Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text(text);
    panel.frame();
}

/// The Scale menu's entry, and what the Artboard and Real World fields read where they show.
fn shown_scale(panel: &Panel) -> (String, Option<[String; 2]>) {
    let menu = panel.value_role("Scale:", Role::COMBO_BOX).expect("the Scale menu has a value");
    let parts = ["Artboard:", "Real World:"].map(|name| panel.shows_role(name, Role::SPIN_BUTTON));
    assert_eq!(parts[0], parts[1], "the two scale fields show together");
    let fields = parts[0].then(|| ["Artboard:", "Real World:"].map(|name| panel.value_role(name, Role::SPIN_BUTTON).unwrap_or_default()));
    (menu, fields)
}

/// The scale the dialog's fields hold.
fn scale(panel: &Panel) -> Value {
    field(&panel.app(), "scale")
}

/// [`shown_scale`] of Custom with its fields reading `parts`.
fn custom(parts: [&str; 2]) -> (String, Option<[String; 2]>) {
    ("Custom".into(), Some(parts.map(str::to_owned)))
}

/// [`shown_scale`] of a named scale.
fn named(scale: &str) -> (String, Option<[String; 2]>) {
    (scale.into(), None)
}

/// Custom scale fields accept the small positive parts that a script can set.
#[test]
fn define_grid_preserves_and_edits_small_scale_parts() {
    for (opening, typed, expected, shown) in [
        (json!([0.0005, 1.0]), "0.0003", json!([0.0003, 1.0]), ["0.0005", "1"]),
        (json!([5e-15, 5e-15]), "0.000000000000003", json!([3e-15, 5e-15]), ["0.000000000000005", "0.000000000000005"]),
    ] {
        let mut panel = scale_panel();
        set(&mut panel.app(), "scale", opening.clone()).unwrap();
        panel.frame();
        assert_eq!(shown_scale(&panel), custom(shown));
        assert_eq!(scale(&panel), opening);

        type_scale(&mut panel, "Artboard:", typed);
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(scale(&panel), expected);
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert_eq!(kind(&panel.app()), None);
        assert_eq!(panel.app().run("perspective.grid.get", json!({})).unwrap()["define"]["scale"], expected);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }
}

#[test]
fn define_grid_accepts_small_scale_from_ordinary_custom_ratio() {
    for name in ["Artboard:", "Real World:"] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        assert_eq!(scale(&panel), json!([1.0, 1.0]));
        type_scale(&mut panel, name, "0.0003");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        let expected = if name == "Artboard:" { json!([0.0003, 1.0]) } else { json!([1.0, 0.0003]) };
        assert_eq!(scale(&panel), expected);
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert_eq!(panel.app().run("perspective.grid.get", json!({})).unwrap()["define"]["scale"], expected);
    }
}

/// Choosing Custom shows the Artboard and Real World fields on the scale there was, and typing a ratio the menu names
/// keeps them. OK defines the grid with the ratio in one undo step, and Cancel changes nothing.
#[test]
fn define_grids_custom_scale_shows_its_fields_at_a_named_ratio() {
    for accept in [true, false] {
        let mut panel = scale_panel();
        assert_eq!(shown_scale(&panel), named("1:1"));
        let before = panel.app().session.active().unwrap().doc.clone();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        let opening = host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields));
        choose_scale(&mut panel, "Custom");
        assert_eq!(shown_scale(&panel), custom(["1", "1"]), "choosing Custom shows its fields");
        assert_eq!(host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields)), opening, "Custom starts from the scale shown");
        // 25 passes through 1:2.
        type_scale(&mut panel, "Real World:", "2");
        assert_eq!(scale(&panel), json!([1.0, 2.0]));
        assert_eq!(shown_scale(&panel), custom(["1", "2"]), "a ratio the menu names keeps the fields");
        panel.type_text("5");
        panel.key(Key::Tab, Modifiers::NONE);
        assert_eq!(shown_scale(&panel), custom(["1", "25"]));
        panel.click(if accept { "OK" } else { "Cancel" });
        panel.frame();
        panel.frame();
        assert_eq!(kind(&panel.app()), None, "the dialog closes");
        if accept {
            assert_eq!(panel.app().run("perspective.grid.get", json!({})).unwrap()["define"]["scale"], json!([1.0, 25.0]));
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1, "OK is one undo step");
            panel.app().run("edit.undo", json!({})).unwrap();
        }
        assert_eq!(panel.app().session.active().unwrap().doc, before);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps);
    }
}

/// Choosing a named scale hides Custom's fields and drops the typing one of them held.
#[test]
fn a_named_define_grid_scale_replaces_the_custom_one_being_typed() {
    const SHOWN: &str = "The Artboard and Real World scale fields are shown.";
    const HIDDEN: &str = "The Artboard and Real World scale fields are hidden.";
    // Chooses `entry` from the Scale menu: how many times the frame of the click, the one after it and a frame half a
    // second later make the announcement `message`, whether the status node shows it in the frame of the click or the
    // one after it, and whether the status node still shows it in the last frame.
    let announced = |panel: &mut Panel, entry: &str, message: &str| {
        panel.click_role("Scale:", Role::COMBO_BOX);
        let at = panel.rect_role(entry, Role::LIST_BOX_OPTION).center();
        panel.take_said();
        panel.click_at_next_frame(at);
        let mut shown = panel.announces(message);
        panel.frame();
        shown |= panel.announces(message);
        panel.advance(0.5);
        panel.frame();
        (panel.take_said().iter().filter(|said| *said == message).count(), shown, panel.announces(message))
    };
    let mut panel = scale_panel();
    assert_eq!(announced(&mut panel, "Custom", SHOWN), (1, true, false), "choosing Custom announces its fields once");
    assert_eq!(announced(&mut panel, "Custom", SHOWN), (0, false, false), "choosing Custom again leaves the fields as they were");
    type_scale(&mut panel, "Real World:", "7");
    assert!(!panel.announces(SHOWN), "typing leaves the fields as they were");
    assert_eq!(scale(&panel), json!([1.0, 7.0]));
    assert_eq!(announced(&mut panel, "1:2", HIDDEN), (1, true, false), "choosing a named scale announces the hidden fields once");
    assert_eq!(shown_scale(&panel), named("1:2"), "a named scale hides the fields");
    assert_eq!(scale(&panel), json!([1.0, 2.0]));
    choose_scale(&mut panel, "Custom");
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["1", "2"]), "the dropped typing does not come back");
    assert_eq!(scale(&panel), json!([1.0, 2.0]));
}

/// Presets and scripted scale changes announce when the scale fields appear or disappear; opening stays quiet.
#[test]
fn define_grid_announces_scale_field_visibility_changes_from_presets_and_scripts() {
    const SHOWN: &str = "The Artboard and Real World scale fields are shown.";
    const HIDDEN: &str = "The Artboard and Real World scale fields are hidden.";
    // Runs `change`: how many times its frames, the next frame and a frame half a second later make the announcement
    // `message`, whether the status node shows it after `change` or in the next frame, and whether the status node still
    // shows it in the last frame.
    let announced = |panel: &mut Panel, message: &str, change: &dyn Fn(&mut Panel)| {
        panel.take_said();
        change(panel);
        let mut shown = panel.announces(message);
        panel.frame();
        shown |= panel.announces(message);
        panel.advance(0.5);
        panel.frame();
        (panel.take_said().iter().filter(|said| *said == message).count(), shown, panel.announces(message))
    };
    let mut panel = scale_panel();
    assert!(!panel.announces(SHOWN) && !panel.announces(HIDDEN), "opening announces no visibility change");
    panel.frame();
    assert!(!panel.announces(SHOWN) && !panel.announces(HIDDEN), "opening stays quiet on the next frame");
    panel.advance(0.5);
    panel.frame();
    assert!(!panel.announces(SHOWN) && !panel.announces(HIDDEN), "opening stays quiet on later frames");
    assert!(!panel.take_said().iter().any(|said| said == SHOWN || said == HIDDEN), "opening makes no visibility announcement");
    assert_eq!(shown_scale(&panel), named("1:1"));

    let preset = |name: &'static str| move |panel: &mut Panel| choose_preset(panel, name);
    assert_eq!(announced(&mut panel, SHOWN, &preset("Two to Three")), (1, true, false), "a custom preset announces the shown fields once");
    assert_eq!(shown_scale(&panel), custom(["2", "3"]));
    assert_eq!(announced(&mut panel, HIDDEN, &preset("Half")), (1, true, false), "a named-scale preset announces the hidden fields once");
    assert_eq!(shown_scale(&panel), named("1:2"));

    let script = |scale: Value| {
        move |panel: &mut Panel| {
            set(&mut panel.app(), "scale", scale.clone()).unwrap();
            panel.frame();
        }
    };
    assert_eq!(announced(&mut panel, SHOWN, &script(json!([2, 3]))), (1, true, false), "a scripted custom scale announces the shown fields once");
    assert_eq!(shown_scale(&panel), custom(["2", "3"]));
    assert_eq!(announced(&mut panel, HIDDEN, &script(json!([1, 4]))), (1, true, false), "a scripted named scale announces the hidden fields once");
    assert_eq!(shown_scale(&panel), named("1:4"));
}

/// A preset chosen in the dialog shows its scale as the menu names it. A preset with a ratio of its own is Custom, and
/// stays Custom while its fields are edited through a ratio the menu names.
#[test]
fn a_define_grid_preset_shows_its_own_scale() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    choose_preset(&mut panel, "Half");
    assert_eq!(scale(&panel), json!([1.0, 2.0]), "the preset's scale is loaded");
    assert_eq!(shown_scale(&panel), named("1:2"), "a preset with a named scale hides the fields");
    choose_preset(&mut panel, "Two to Three");
    assert_eq!(shown_scale(&panel), custom(["2", "3"]));
    type_scale(&mut panel, "Artboard:", "1");
    type_scale(&mut panel, "Real World:", "2");
    assert_eq!(shown_scale(&panel), custom(["1", "2"]), "editing a loaded ratio keeps its fields");
}

/// Save Grid as Preset keeps the Custom fields visible. Define Grid shows the saved preset's scale by its ratio.
#[test]
fn saving_a_grid_preset_shows_its_scale_in_define_grid() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    panel.click("Save Preset…");
    panel.frame();
    assert!(panel.shows("Name:"));
    assert_eq!(shown_scale(&panel), custom(["1", "1"]));
    let name = field(&panel.app(), "name");
    panel.click("OK");
    panel.frame();
    assert!(panel.shows_role("Preset:", Role::COMBO_BOX));
    assert_eq!(field(&panel.app(), "name"), name);
    assert_eq!(shown_scale(&panel), named("1:1"));

    choose_scale(&mut panel, "Custom");
    type_scale(&mut panel, "Artboard:", "2");
    type_scale(&mut panel, "Real World:", "3");
    panel.click("Save Preset…");
    panel.frame();
    let name = field(&panel.app(), "name");
    panel.click("OK");
    panel.frame();
    assert!(panel.shows_role("Preset:", Role::COMBO_BOX));
    assert_eq!(field(&panel.app(), "name"), name);
    assert_eq!(shown_scale(&panel), custom(["2", "3"]));
}

/// The dialog's `scale` field, set as a script sets it while no scale field has the focus: a named ratio hides Custom's
/// fields, another ratio shows them, and a refused value or another field leaves them.
#[test]
fn setting_define_grids_scale_field_shows_that_scale() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    assert!(set(&mut panel.app(), "scale", json!([0, 0])).is_err());
    set(&mut panel.app(), "opacity", json!(40)).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["1", "1"]), "a refused scale and another field keep Custom");
    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), named("1:4"), "a named ratio hides the fields");
    set(&mut panel.app(), "scale", json!([2, 3])).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["2", "3"]));
}

/// A scripted named scale keeps both fields while either has focus. Committing a different ratio keeps them visible.
#[test]
fn a_scripted_named_scale_keeps_define_grids_focused_fields_until_focus_leaves_them() {
    const HIDDEN: &str = "The Artboard and Real World scale fields are hidden.";
    // What is done in Real World, and what it holds afterwards.
    for (edit, real_world) in [("", "4"), ("2", "2"), ("4", "4"), ("7x", "4"), ("7 cleared", "4"), ("ArrowUp", "5")] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        type_scale(&mut panel, "Artboard:", "7");
        set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
        panel.frame();
        assert_eq!(shown_scale(&panel), custom(["1", "4"]), "the focused fields stay on the script's ratio");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
        assert_eq!(shown_scale(&panel), custom(["1", "4"]), "Tab between the two fields keeps them");
        panel.key(Key::Tab, Modifiers::SHIFT);
        assert!(panel.focused_role("Artboard:", Role::SPIN_BUTTON));
        assert_eq!(shown_scale(&panel), custom(["1", "4"]), "Shift+Tab between the two fields keeps them");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.click_role("Artboard:", Role::SPIN_BUTTON);
        panel.frame();
        assert!(panel.focused_role("Artboard:", Role::SPIN_BUTTON));
        assert_eq!(shown_scale(&panel), custom(["1", "4"]), "a click on the other field keeps them");
        assert_eq!(scale(&panel), json!([1.0, 4.0]), "the typing before the script sets nothing");
        panel.key(Key::Tab, Modifiers::NONE);
        match edit {
            "7x" => {
                type_scale(&mut panel, "Real World:", "7");
                assert_eq!(scale(&panel), json!([1.0, 7.0]), "typing proposes a ratio");
                panel.type_text("x");
            }
            "7 cleared" => {
                type_scale(&mut panel, "Real World:", "7");
                assert_eq!(scale(&panel), json!([1.0, 7.0]), "typing proposes a ratio");
                panel.key(Key::Backspace, Modifiers::NONE);
            }
            "ArrowUp" => panel.key(Key::ArrowUp, Modifiers::NONE),
            "" => {}
            value => type_scale(&mut panel, "Real World:", value),
        }
        assert!(!panel.announces(HIDDEN), "the fields still show");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        let changed = real_world != "4";
        let expected = if changed { custom(["1", real_world]) } else { named("1:4") };
        assert_eq!(shown_scale(&panel), expected, "the fields once the focus has left them, with edit {edit:?}");
        assert_eq!(scale(&panel), json!([1.0, real_world.parse::<f64>().unwrap()]));
        assert_eq!(panel.announces(HIDDEN), !changed, "hiding the fields is announced");
        panel.advance(0.5);
        panel.frame();
        assert!(!panel.announces(HIDDEN), "the announcement clears");
        if changed {
            type_scale(&mut panel, "Real World:", "7");
            panel.type_text("x");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
            assert_eq!(shown_scale(&panel), custom(["1", real_world]), "a canceled edit goes back to the committed ratio");
        }
    }
}

/// A script's named scale set between the press that focuses Real World and the next frame keeps the fields.
#[test]
fn a_scripted_named_scale_keeps_define_grids_fields_after_a_pointer_press() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    let pos = panel.rect_role("Real World:", Role::SPIN_BUTTON).center();
    panel.frame_with(vec![Event::PointerMoved(pos)]);
    panel.frame_with(vec![
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["1", "4"]), "the fields stay under the press");
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    panel.release();
}

/// Tabbing away during a wheel edit keeps both custom scale fields visible until the different ratio commits.
#[test]
fn a_wheel_edit_after_a_scripted_scale_keeps_the_custom_fields_on_tab() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    panel.click_role("Real World:", Role::SPIN_BUTTON);
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    set(&mut panel.app(), "scale", json!([1, 2])).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["1", "2"]));

    panel.wheel_field("Real World:", -1);
    assert_eq!(scale(&panel), json!([1.0, 1.0]), "the wheel proposes a named ratio");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert!(panel.focused_role("Gridline every:", Role::SPIN_BUTTON));
    assert_eq!(shown_scale(&panel), custom(["1", "1"]), "the fields stay visible during the wheel edit");

    panel.end_wheel();
    assert_eq!(scale(&panel), json!([1.0, 1.0]));
    assert_eq!(shown_scale(&panel), custom(["1", "1"]), "the committed wheel edit keeps the fields visible");
}

/// A scripted scale ends a wheel edit of Real World that shows the same three decimals, and the field keeps its place.
/// The next wheel edit steps from the script's number.
#[test]
fn a_scripted_scale_replaces_an_unfocused_wheel_proposal_at_the_same_display_precision() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    let real_world = "Real World:";
    panel.click_role(real_world, Role::SPIN_BUTTON);
    panel.key(Key::Tab, Modifiers::NONE);
    panel.wheel_on(real_world, 1);
    assert!(!panel.focused_role(real_world, Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 2.0]), "the wheel proposes a new scale");
    let before = panel.rect_role(real_world, Role::SPIN_BUTTON);

    set(&mut panel.app(), "scale", json!([1, 2.0001])).unwrap();
    panel.frame();
    assert_eq!(panel.rect_role(real_world, Role::SPIN_BUTTON), before, "the scripted scale keeps the field's rectangle");
    panel.end_wheel();
    assert_eq!(scale(&panel), json!([1.0, 2.0001]), "ending the wheel leaves the scripted precision intact");

    set(&mut panel.app(), "scale", json!([1, 7])).unwrap();
    panel.frame();
    panel.wheel_on(real_world, 1);
    panel.end_wheel();
    assert_eq!(scale(&panel), json!([1.0, 8.0]), "the next wheel edit steps from the script's number");
}

/// Hiding and reopening the scale fields during a wheel edit preserves the scripted ratio.
#[test]
fn reopening_custom_during_a_wheel_edit_keeps_the_scripted_scale() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    let real_world = "Real World:";
    panel.click_role(real_world, Role::SPIN_BUTTON);
    panel.key(Key::Tab, Modifiers::NONE);
    panel.wheel_on(real_world, 1);
    assert!(!panel.focused_role(real_world, Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 2.0]), "the wheel proposes a new scale");

    set(&mut panel.app(), "scale", json!([1, 1])).unwrap();
    panel.frame();
    assert_eq!(shown_scale(&panel), named("1:1"));

    set(&mut panel.app(), "scale", json!([1, 3])).unwrap();
    panel.frame();
    assert!(shown_scale(&panel).1.is_some());
    panel.end_wheel();
    assert_eq!(scale(&panel), json!([1.0, 3.0]), "the lost wheel edit leaves the script's scale");
}

/// A scale write during a wheel edit leaves the typing in Gridline every cancelable, including while its Edit menu is open.
#[test]
fn a_scripted_scale_during_a_wheel_edit_keeps_gridline_typing_cancelable() {
    for menu in [false, true] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        let before = field(&panel.app(), "gridline");
        panel.click_role("Real World:", Role::SPIN_BUTTON);
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(panel.focused_role("Gridline every:", Role::SPIN_BUTTON));
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        assert_ne!(field(&panel.app(), "gridline"), before, "typing proposes a new spacing");

        panel.wheel_on("Real World:", 1);
        assert_eq!(scale(&panel), json!([1.0, 2.0]), "the wheel proposes a new scale");
        assert!(panel.focused_role("Gridline every:", Role::SPIN_BUTTON));
        if menu {
            panel.key(Key::F10, Modifiers::SHIFT);
            panel.frame();
            assert!(panel.shows_role("Select All", Role::MENU_ITEM));
            assert!(!panel.focused_role("Gridline every:", Role::SPIN_BUTTON));
        }
        set(&mut panel.app(), "scale", json!([2, 3])).unwrap();
        if menu {
            panel.key(Key::Escape, Modifiers::NONE);
            panel.frame();
            assert!(!panel.shows_role("Select All", Role::MENU_ITEM));
            assert!(panel.focused_role("Gridline every:", Role::SPIN_BUTTON));
        }
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(field(&panel.app(), "gridline"), before, "canceling the typing restores its spacing (menu: {menu})");
        assert_eq!(scale(&panel), json!([2.0, 3.0]));
    }
}

/// A scripted scale leaves the number being typed in another field, and another scripted field leaves the number being
/// typed in Real World: canceling the typing restores the number before it.
#[test]
fn a_scripted_field_leaves_the_number_being_typed_in_another_one() {
    for (typing, key, value) in [("Gridline every:", "scale", json!([2.0, 3.0])), ("Real World:", "opacity", json!(40.0))] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        type_scale(&mut panel, "Real World:", "2");
        panel.key(Key::Tab, Modifiers::NONE);
        let before = panel.value_role(typing, Role::SPIN_BUTTON);
        type_scale(&mut panel, typing, "7");
        assert_ne!(panel.value_role(typing, Role::SPIN_BUTTON), before);
        set(&mut panel.app(), key, value.clone()).unwrap();
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(field(&panel.app(), key), value, "the script sets {key}");
        assert_eq!(panel.value_role(typing, Role::SPIN_BUTTON), before, "canceling the typing in {typing} restores its number");
    }
}

/// Committing another ratio after a scripted named scale keeps the fields, also when a later edit returns to the scripted
/// ratio.
#[test]
fn a_ratio_committed_after_a_scripted_scale_keeps_define_grids_fields() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    panel.click_role("Real World:", Role::SPIN_BUTTON);
    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.frame();
    type_scale(&mut panel, "Real World:", "2");
    panel.key(Key::Tab, Modifiers::SHIFT);
    assert!(panel.focused_role("Artboard:", Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 2.0]));
    type_scale(&mut panel, "Real World:", "4");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert_eq!(scale(&panel), json!([1.0, 4.0]));
    assert_eq!(shown_scale(&panel), custom(["1", "4"]), "a committed ratio of its own keeps the fields");
}

/// A scripted scale discards a pending Artboard expression and keeps keyboard navigation through both fields.
#[test]
fn a_scripted_scale_discards_the_pending_artboard_expression() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    type_scale(&mut panel, "Artboard:", "3+4");
    assert_eq!(shown_scale(&panel), custom(["3+4", "1"]));
    assert_eq!(scale(&panel), json!([1.0, 1.0]));

    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.key(Key::Tab, Modifiers::NONE);
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 4.0]));
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert_eq!(scale(&panel), json!([1.0, 4.0]));
    assert_eq!(shown_scale(&panel), named("1:4"));
}

/// A scripted scale discards pending Real World text, including when the script sets the starting ratio.
#[test]
fn leaving_real_world_keeps_the_scripted_scale_over_a_pending_edit() {
    for (scripted, shown) in [([1.0, 1.0], named("1:1")), ([1.0, 4.0], named("1:4")), ([2.0, 3.0], custom(["2", "3"]))] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        type_scale(&mut panel, "Real World:", "7");
        assert_eq!(scale(&panel), json!([1.0, 7.0]));
        set(&mut panel.app(), "scale", json!(scripted)).unwrap();
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(scale(&panel), json!(scripted), "the typing before the script sets nothing");
        assert_eq!(shown_scale(&panel), shown, "the script's scale shows on blur");
    }
}

/// Text that commits no number after a script set the scale leaves the script's scale, not the ratio typed before it.
#[test]
fn text_without_a_number_keeps_the_scripted_scale_over_the_earlier_typing() {
    for (typed, scripted, clear) in [("7", 4.0, false), ("7", 4.0, true), ("4", 4.0, false), ("4", 4.0, true), ("4", 4.0001, false)] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        panel.click_role("Real World:", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        set(&mut panel.app(), "scale", json!([1.0, scripted])).unwrap();
        if clear {
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
        } else {
            panel.type_text("x");
        }
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(scale(&panel), json!([1.0, scripted]), "{typed} typed before the script, cleared after it: {clear}");
    }
}

/// The Real World Edit menu preserves the proposed ratio. Both fields stay visible when Tab commits it.
#[test]
fn real_world_edit_menu_keeps_the_pending_scale() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    panel.click_role("Real World:", Role::SPIN_BUTTON);
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.frame();
    type_scale(&mut panel, "Real World:", "8");

    panel.key(Key::F10, Modifiers::SHIFT);
    panel.frame();
    assert!(panel.shows_role("Select All", Role::MENU_ITEM), "the menu opened by key stays");
    assert!(!panel.focused_role("Real World:", Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 8.0]));
    assert_eq!(shown_scale(&panel), custom(["1", "8"]));

    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows_role("Select All", Role::MENU_ITEM));
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert!(!panel.focused_role("Real World:", Role::SPIN_BUTTON));
    assert_eq!(scale(&panel), json!([1.0, 8.0]));
    assert_eq!(shown_scale(&panel), custom(["1", "8"]));
}

/// A scripted scale replaces the number being typed in Real World, also while the field's Edit menu is open: canceling
/// the typing that follows goes back to the script's number.
#[test]
fn a_scripted_scale_under_the_real_world_edit_menu_ends_the_typing_before_it() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    type_scale(&mut panel, "Real World:", "4");
    panel.key(Key::F10, Modifiers::SHIFT);
    panel.frame();
    assert!(panel.shows_role("Select All", Role::MENU_ITEM));
    set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
    panel.frame();
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
    panel.type_text("x");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert_eq!(scale(&panel), json!([1.0, 4.0]), "the script's number stays");
}

/// The Edit menu keeps both scale fields visible at a scripted named ratio, even with an empty Real World field.
#[test]
fn real_world_edit_menu_keeps_the_scripted_scale_until_tab() {
    for clear in [false, true] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        panel.click_role("Real World:", Role::SPIN_BUTTON);
        assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
        set(&mut panel.app(), "scale", json!([1, 4])).unwrap();
        panel.frame();
        if clear {
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
        }
        assert_eq!(shown_scale(&panel), custom(["1", if clear { "" } else { "4" }]));

        panel.key(Key::F10, Modifiers::SHIFT);
        panel.frame();
        assert!(panel.shows_role("Select All", Role::MENU_ITEM));
        assert!(shown_scale(&panel).1.is_some());
        assert!(!panel.focused_role("Real World:", Role::SPIN_BUTTON));

        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert!(!panel.shows_role("Select All", Role::MENU_ITEM));
        assert!(shown_scale(&panel).1.is_some());
        assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));

        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(shown_scale(&panel), named("1:4"));
        assert_eq!(scale(&panel), json!([1.0, 4.0]));
    }
}

/// A named scale set while the Real World Edit menu holds focus keeps both fields visible until Tab moves focus away.
#[test]
fn scripting_a_named_scale_during_the_real_world_edit_menu_keeps_the_fields_until_tab() {
    for opened_by in ["key", "right click", "screen reader"] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        assert_eq!(shown_scale(&panel), custom(["1", "1"]));
        match opened_by {
            "key" => {
                panel.click_role("Real World:", Role::SPIN_BUTTON);
                assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));
                panel.key(Key::F10, Modifiers::SHIFT);
            }
            "right click" => panel.secondary_click_role("Real World:", Role::SPIN_BUTTON),
            _ => panel.show_context_menu("Real World:"),
        }
        panel.frame();
        assert!(panel.shows_role("Select All", Role::MENU_ITEM), "the menu opens by {opened_by}");
        assert!(!panel.focused_role("Real World:", Role::SPIN_BUTTON));
        set(&mut panel.app(), "scale", json!([1, 8])).unwrap();
        panel.frame();
        assert!(panel.shows_role("Select All", Role::MENU_ITEM), "the menu opened by {opened_by} stays");
        assert!(shown_scale(&panel).1.is_some());

        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert!(!panel.shows_role("Select All", Role::MENU_ITEM));
        assert!(shown_scale(&panel).1.is_some());
        assert!(panel.focused_role("Real World:", Role::SPIN_BUTTON));

        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert_eq!(shown_scale(&panel), named("1:8"));
        assert_eq!(scale(&panel), json!([1.0, 8.0]));
    }
}

/// A named scale set while another field's Edit menu is open keeps the rows in place under the menu, then shows itself
/// once the menu closes.
#[test]
fn scripting_a_named_scale_under_another_fields_menu_shows_it_when_the_menu_closes() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    panel.secondary_click_role("Gridline every:", Role::SPIN_BUTTON);
    panel.frame();
    assert!(panel.shows_role("Select All", Role::MENU_ITEM));
    set(&mut panel.app(), "scale", json!([1, 8])).unwrap();
    panel.frame();
    assert!(panel.shows_role("Select All", Role::MENU_ITEM));
    assert_eq!(shown_scale(&panel), custom(["1", "8"]), "the rows stay under the open menu");

    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert!(!panel.shows_role("Select All", Role::MENU_ITEM));
    assert_eq!(shown_scale(&panel), named("1:8"), "the closed menu leaves the named scale");
}

/// A refused batch leaves the number being typed in Real World as it was: canceling the typing restores the number
/// before it.
#[test]
fn a_refused_define_grid_batch_keeps_the_scale_typing_cancelable() {
    let mut panel = scale_panel();
    choose_scale(&mut panel, "Custom");
    type_scale(&mut panel, "Real World:", "7");
    let ctx = window(&panel.app());
    let fields = vec![("scale".into(), json!([1, 4])), ("distance".into(), json!(-5))];
    assert!(host(&panel.app(), |h| h.set_json_fields(&ctx, dialog_id(super::perspective_grid::KIND), &fields)).is_err());
    panel.frame();
    assert_eq!(shown_scale(&panel), custom(["1", "7"]), "the refused batch keeps the typed number");
    panel.type_text("x");
    panel.key(Key::Tab, Modifiers::NONE);
    panel.frame();
    assert_eq!(scale(&panel), json!([1.0, 1.0]), "leaving on text that is not a number restores the one before the typing");
    assert_eq!(shown_scale(&panel), custom(["1", "1"]));
}

/// A refused batch keeps every field, Custom's display mode, and pending scale text.
#[test]
fn a_refused_define_grid_batch_keeps_custom_scale_at_a_named_ratio() {
    for pending in [false, true] {
        let mut panel = scale_panel();
        choose_scale(&mut panel, "Custom");
        assert_eq!(shown_scale(&panel), custom(["1", "1"]));
        if pending {
            type_scale(&mut panel, "Artboard:", "3+4");
        }
        let before = host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields));
        for ratio in [[1, 1], [1, 2]] {
            let ctx = window(&panel.app());
            let fields = vec![("scale".into(), json!(ratio)), ("opacity".into(), json!(40)), ("distance".into(), json!(-5))];
            let result = host(&panel.app(), |h| h.set_json_fields(&ctx, dialog_id(super::perspective_grid::KIND), &fields));
            assert!(result.is_err(), "the later invalid distance refuses the batch");
            assert_eq!(host(&panel.app(), |h| h.open_dialogs().pop().and_then(|d| d.fields)), before, "the batch changes no fields");
            panel.frame();
            let artboard = if pending { "3+4" } else { "1" };
            assert_eq!(shown_scale(&panel), custom([artboard, "1"]), "the refused batch keeps Custom and both scale fields");
        }
        if pending {
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
            assert_eq!(scale(&panel), json!([7.0, 1.0]), "Tab commits the preserved expression");
        }
    }
}

/// A refusal of OK stays while Custom shows the same ratio, and goes once the ratio changes.
#[test]
fn choosing_custom_scale_keeps_why_ok_was_refused() {
    let mut panel = scale_panel();
    panel.click("Cancel");
    panel.app().run("ui.savePerspectivePreset", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "name", json!("[2P-Normal View]")).unwrap();
    panel.frame();
    panel.click("OK");
    panel.frame();
    let held = |panel: &Panel| host(&panel.app(), |h| h.held_state(dialog_id(super::perspective_grid::KIND)));
    let refused = held(&panel);
    assert!(matches!(refused, Some(HeldOk::Refused(_))), "a built-in preset's name is refused: {refused:?}");
    choose_scale(&mut panel, "Custom");
    assert_eq!(held(&panel), refused, "Custom at the same ratio keeps the refusal");
    type_scale(&mut panel, "Real World:", "2");
    assert!(!matches!(held(&panel), Some(HeldOk::Refused(_))), "another ratio clears the refusal");
}

#[test]
fn enter_is_ok_in_define_grid_and_save_grid_as_preset() {
    let mut app = app();
    // Define Grid: Enter in the focused field defines the grid and closes the dialog.
    app.run("ui.perspectiveGridDialog", json!({})).unwrap();
    set(&mut app, "angle", json!(30)).unwrap();
    frame(&mut app);
    frame(&mut app);
    assert!(window(&app).memory(|m| m.focused()).is_some(), "a field of the dialog has the focus");
    enter(&mut app);
    assert_eq!(kind(&app), None, "Enter closes Define Grid");
    assert!((grid(&app).viewing_angle() - 30.0).abs() < 1e-9, "Enter defines the grid");
    // Save Grid as Preset: Enter in the name field saves the preset and closes the dialog.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    frame(&mut app);
    frame(&mut app);
    assert!(window(&app).memory(|m| m.focused()).is_some(), "a field of the dialog has the focus");
    enter(&mut app);
    assert_eq!(kind(&app), None, "Enter closes Save Grid as Preset");
    assert_eq!(app.session.prefs.perspective_presets.len(), 1, "Enter saves the preset");
    // A name the presets refuse: Enter files it, the refusal shows, and the dialog stays.
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    set(&mut app, "name", json!("[2P-Normal View]")).unwrap();
    frame(&mut app);
    frame(&mut app);
    enter(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(super::perspective_grid::KIND), "a refused name keeps the dialog open");
    assert_eq!(app.session.prefs.perspective_presets.len(), 1);
}

#[test]
fn the_presets_manager_creates_edits_and_deletes_presets() {
    use super::perspective_presets::{self, Action};
    let mut app = app();
    app.run("ui.perspectivePresetsDialog", json!({"selected": "[3P-Normal View]"})).unwrap();
    frame(&mut app);
    let press = |app: &mut VectorcraftApp, act: Action, current: &str| {
        perspective_presets::run(app, act, current).unwrap();
        frame(app);
    };
    // New… opens the editor on a copy of the selected preset; its OK comes back here.
    press(&mut app, Action::New, "[3P-Normal View]");
    assert_eq!((kind(&app).as_deref(), field(&app, "kind")), (Some(super::perspective_grid::KIND), json!(3)));
    set(&mut app, "name", json!("Canyon")).unwrap();
    set(&mut app, "opacity", json!(90)).unwrap();
    ok(&mut app);
    assert_eq!((kind(&app).as_deref(), field(&app, "selected")), (Some(perspective_presets::KIND), json!("Canyon")));
    // Edit… renames it.
    press(&mut app, Action::Edit, "Canyon");
    set(&mut app, "name", json!("Gorge")).unwrap();
    ok(&mut app);
    assert_eq!(field(&app, "selected"), json!("Gorge"));
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gorge"]);
    assert_eq!(app.session.prefs.perspective_presets[0].opacity, 90.0);
    // Its type's menu lists it in a slot, which applies it.
    assert_eq!(crate::menus::dynamic_label(&app, "ui.perspectiveUserPreset3.1", ""), "Gorge");
    assert!(
        ["ui.perspectiveUserPreset3.2", "ui.perspectiveUserPreset2.1"]
            .iter()
            .all(|id| crate::menus::shown_state(&app, id, &serde_json::Value::Null).is_none())
    );
    app.run("ui.perspectiveUserPreset3.1", json!({})).unwrap();
    assert_eq!(grid(&app).name, "Gorge");
    // Delete selects the one above it.
    press(&mut app, Action::Delete, "Gorge");
    assert!(app.session.prefs.perspective_presets.is_empty());
    assert_eq!(field(&app, "selected"), json!("[3P-Low View]"));
    assert!(app.run("ui.perspectiveUserPreset3.1", json!({})).is_err());
}

/// The presets manager's `selected` takes a saved preset's name in any case, accented letters
/// included. Of two names that differ only in case, each selects its own preset.
#[test]
fn the_presets_manager_selects_accented_names_in_any_case() {
    let mut app = app();
    app.run("perspective.presets.save", json!({"name": "Étage"})).unwrap();
    app.run("ui.perspectivePresetsDialog", json!({})).unwrap();
    frame(&mut app);
    set(&mut app, "selected", json!("étage")).unwrap();
    assert_eq!(field(&app, "selected"), json!("Étage"));
    let other = GridDefinition { name: "étage".into(), ..app.session.prefs.perspective_presets[0].clone() };
    app.session.prefs.perspective_presets.push(other);
    frame(&mut app);
    set(&mut app, "selected", json!("étage")).unwrap();
    assert_eq!(field(&app, "selected"), json!("étage"));
}

/// The Save Grid as Preset and preset editor requests in docs/control-protocol.md that the test sends.
const CONTROL_PRESETS: [&str; 3] = [
    "Define Grid, Save Grid as Preset and the preset editor list the same fields in `ui.inspect`, which does not say which one is open; a client knows from the request that opened the dialog.",
    "(`ui.savePerspectivePreset`) opens the same dialog with `name` a new preset name; OK saves and closes",
    "open the preset editor (`perspectiveGrid` with `name` the preset's name; Edit… renames the preset when `name` changes)",
];

/// Save Grid as Preset and the preset editor as docs/control-protocol.md describes them, answered with requests
/// sent as an agent sends them: both list the grid's fields and no mode, `name` names the saved preset, and in the
/// editor a new `name` renames it.
#[test]
fn the_documented_perspective_preset_requests_save_and_rename_presets() {
    use super::perspective_presets::{self, Action};
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_PRESETS);
    let send = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let r = crate::testing::control_reply(app, method, params.clone());
        assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
    };
    let listed = |app: &VectorcraftApp| {
        let ctx = window(app);
        crate::control::inspect(app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("a dialog is listed")
    };
    let mut app = app();
    app.run("ui.savePerspectivePreset", json!({})).unwrap();
    frame(&mut app);
    let save = listed(&app);
    assert_eq!(save["key"], json!(super::perspective_grid::KIND), "{save}");
    let name = save["fields"]["name"].as_str().expect("the suggested preset name is a string");
    assert!(!name.is_empty(), "{save}");
    assert!(app.session.perspective_presets().iter().all(|preset| preset.name != name), "{save}");
    for mode in ["__mode", "__from", "__original"] {
        assert!(save["fields"].get(mode).is_none(), "Save Grid as Preset lists no `{mode}`: {save}");
    }
    send(&mut app, "ui.dialog.set", json!({"field": "name", "value": "Deep"}));
    send(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(kind(&app), None, "OK saves and closes");
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Deep"]);
    // Edit… in the presets manager opens the editor on the preset; a new `name` renames it.
    app.run("ui.perspectivePresetsDialog", json!({"selected": "Deep"})).unwrap();
    frame(&mut app);
    perspective_presets::run(&mut app, Action::Edit, "Deep").unwrap();
    frame(&mut app);
    let edit = listed(&app);
    assert_eq!((edit["key"].clone(), edit["fields"]["name"].clone()), (json!(super::perspective_grid::KIND), json!("Deep")), "{edit}");
    assert_eq!(
        edit["fields"].as_object().map(|f| f.keys().cloned().collect::<Vec<_>>()),
        save["fields"].as_object().map(|f| f.keys().cloned().collect::<Vec<_>>()),
        "the editor lists the same fields as Save Grid as Preset"
    );
    send(&mut app, "ui.dialog.set", json!({"field": "name", "value": "Deeper"}));
    send(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(kind(&app).as_deref(), Some(perspective_presets::KIND), "the editor's OK returns to the presets");
    assert_eq!(app.session.prefs.perspective_presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Deeper"]);
}

/// Export… suggests the selected preset's name as the file name, a built-in one's without its brackets.
#[test]
fn the_presets_manager_exports_to_a_file_named_after_the_preset() {
    use super::perspective_presets::{self, Action};
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    app.run("perspective.presets.save", json!({"name": "Street"})).unwrap();
    app.run("ui.perspectivePresetsDialog", json!({"selected": "Street"})).unwrap();
    frame(&mut app);
    for (preset, stem) in [("Street", "Street"), ("[2P-High View]", "2P-High View")] {
        perspective_presets::run(&mut app, Action::Export, preset).unwrap();
        assert!(
            picker.requests().last().and_then(|r| r.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
                name,
                stem,
                "vcperspective"
            )),
            "{preset}"
        );
        picker.cancel();
        frame(&mut app);
    }
}

#[test]
fn the_presets_manager_imports_browser_contents_and_desktop_paths() {
    use super::perspective_presets::{self, Action};
    use vectorcraft_engine::cmd::perspgrid::PRESET_FORMAT;

    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    let ctx = window(&app);
    let fixture = |name: &str| json!({"format": PRESET_FORMAT, "presets": [{"name": name}]}).to_string();
    app.run("ui.perspectivePresetsDialog", json!({})).unwrap();
    let default = "[1P-Normal View]";

    perspective_presets::run(&mut app, Action::Import, default).unwrap();
    picker.answer_contents(&[("Browser.vcperspective", fixture("Browser").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Browser").is_some(), "the selected browser file adds its preset");
    assert_eq!(field(&app, "selected"), json!("Browser"));

    let dir = vectorcraft_testkit::TempDir::new("perspective-presets-picker");
    let file = dir.join("Desktop.vcperspective");
    std::fs::write(&file, fixture("Desktop")).unwrap();
    perspective_presets::run(&mut app, Action::Import, "Browser").unwrap();
    picker.answer(&[file.to_str().unwrap()]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Desktop").is_some(), "the selected desktop file adds its preset");
    assert_eq!(field(&app, "selected"), json!("Desktop"));

    perspective_presets::run(&mut app, Action::Import, "Desktop").unwrap();
    picker.cancel();
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(app.session.prefs.perspective_presets.len(), 2);
    assert_eq!(field(&app, "selected"), json!("Desktop"));
}

#[test]
fn a_late_perspective_import_leaves_the_reopened_managers_selection_alone() {
    use super::perspective_presets::{self, Action, KIND};
    use vectorcraft_engine::cmd::perspgrid::PRESET_FORMAT;

    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    let ctx = window(&app);
    let preset = |name: &str| json!({"format": PRESET_FORMAT, "presets": [{"name": name}]}).to_string();
    app.run("ui.perspectivePresetsDialog", json!({})).unwrap();
    perspective_presets::run(&mut app, Action::Import, "[1P-Normal View]").unwrap();
    assert_eq!(picker.requests().len(), 1);
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    let selected = "[2P-Normal View]";
    app.run("ui.perspectivePresetsDialog", json!({"selected": selected})).unwrap();
    picker.answer_contents(&[("First.vcperspective", preset("First").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("First").is_some(), "the file still imports into saved presets");
    assert_eq!(field(&app, "selected"), json!(selected), "the reopened manager keeps its choice");

    perspective_presets::run(&mut app, Action::Import, selected).unwrap();
    picker.answer_contents(&[("Second.vcperspective", preset("Second").as_bytes())]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(app.session.perspective_preset("Second").is_some());
    assert_eq!(field(&app, "selected"), json!("Second"), "the current manager selects its own import");
}

#[test]
fn perspective_preset_menus_list_the_views_of_each_type() {
    let app = app();
    let entries = crate::menus::menu_entries(&app);
    let under = |sub: &str| entries.iter().filter(|e| e.path.iter().any(|p| p == sub)).map(|e| e.label.clone()).collect::<Vec<_>>();
    assert_eq!(under("One Point Perspective"), ["[1P-Normal View]", "[1P-Low View]", "[1P-High View]"]);
    assert_eq!(under("Three Point Perspective"), ["[3P-Normal View]", "[3P-Low View]"]);
    let presets = entries.iter().find(|e| e.command.as_deref() == Some("ui.perspectivePresetsDialog")).unwrap();
    assert_eq!((presets.label.as_str(), presets.path.first().map(String::as_str)), ("Perspective Grid Presets…", Some("Edit")));
}

#[test]
fn perspective_grid_view_toggles_flip_their_labels_and_checks() {
    use crate::menus::{checked, dynamic_label};
    let mut app = app();
    assert_eq!(dynamic_label(&app, "perspective.grid.show", ""), "Show Grid");
    assert_eq!(checked(&app, "perspective.grid.snap", &Value::Null), Some(true), "Snap to Grid is on by default");
    app.run("perspective.grid.show", json!({})).unwrap();
    app.run("perspective.grid.rulers", json!({})).unwrap();
    app.run("perspective.grid.lock", json!({})).unwrap();
    app.run("perspective.grid.lockStation", json!({})).unwrap();
    app.run("perspective.grid.snap", json!({})).unwrap();
    assert_eq!(
        ["perspective.grid.show", "perspective.grid.rulers", "perspective.grid.lock"].map(|id| dynamic_label(&app, id, "")),
        ["Hide Grid", "Hide Rulers", "Unlock Grid"]
    );
    assert_eq!(checked(&app, "perspective.grid.lockStation", &Value::Null), Some(true));
    assert_eq!(checked(&app, "perspective.grid.snap", &Value::Null), Some(false));
    let entries = crate::menus::menu_entries(&app);
    let labels: Vec<&str> = entries.iter().filter(|e| e.path.last().is_some_and(|p| p == "Perspective Grid")).map(|e| e.label.as_str()).collect();
    assert_eq!(&labels[..6], ["Hide Grid", "Hide Rulers", "Snap to Grid", "Unlock Grid", "Lock Station Point", "Define Grid…"]);
}

#[test]
fn perspective_grid_options_hold_automatic_plane_positioning() {
    let mut app = app();
    app.run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
    assert_eq!((field(&app, "anchorPoint"), field(&app, "gridlineIntersection")), (json!(true), json!(true)), "both on by default");
    frame(&mut app);
    set(&mut app, "gridlineIntersection", json!(false)).unwrap();
    frame(&mut app);
    ok(&mut app);
    assert_eq!(kind(&app), None);
    let o = app.session.prefs.perspective_widget;
    assert!(o.anchor_point && !o.gridline_intersection && o.show);
    // The dialog opens on what was set, and a value that is not true or false is refused.
    app.run("tool.options", json!({"tool": "perspectiveGrid"})).unwrap();
    assert_eq!(field(&app, "gridlineIntersection"), json!(false));
    assert!(set(&mut app, "anchorPoint", json!("off")).is_err());
    assert!(app.session.prefs.perspective_widget.anchor_point);
}

#[test]
fn digit_keys_switch_planes_and_the_widget_follows_the_window() {
    let mut app = app();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let ctx = window(&app);
    // The keymap builds in the first pass.
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    let key = |app: &mut VectorcraftApp, k: egui::Key| {
        let press = |pressed| egui::Event::Key { key: k, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        crate::tests::synthetic::key_frame(app, &ctx, vec![press(true)]);
        crate::tests::synthetic::key_frame(app, &ctx, vec![press(false)]);
    };
    key(&mut app, egui::Key::Num3);
    assert_eq!(grid(&app).plane.id(), "right");
    key(&mut app, egui::Key::Num2);
    assert_eq!(grid(&app).plane.id(), "ground");
    // The window the widget stays in, with the scroll bars' strips: none before the canvas is laid out.
    let (bar_x, bar_y) = app.canvas.scroll_bar_strips;
    assert!(bar_x > 0.0 && bar_y > 0.0, "the canvas pass measures the scroll bars: {bar_x} {bar_y}");
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let f = app.screen_frame().unwrap();
    assert_eq!(f.size, (800.0, 600.0));
    assert_eq!(f.bars, (f64::from(bar_x), f64::from(bar_y)));
    let z = app.view().unwrap().zoom;
    assert!((f.right.x - 1.0 / z).abs() < 1e-9 && f.right.y.abs() < 1e-9);
    assert_eq!(app.view_info().screen, Some(f));
    // Full Screen Mode shows no scroll bars: the window is the whole canvas.
    app.ui.screen_mode = 2;
    crate::tests::synthetic::key_frame(&mut app, &ctx, vec![]);
    assert_eq!(app.canvas.scroll_bar_strips, (0.0, 0.0));
}
