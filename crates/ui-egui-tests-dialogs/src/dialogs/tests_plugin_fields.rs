//! A plug-in's parameters in its dialog as its manifest presents them (docs/plugins.md ›
//! Parameters): the rows the manifest makes, help on the labels and a button to its page, and
//! parameters shown only while their `visibleWhen` holds. The plug-in is removed after each test:
//! plug-ins are process-wide.

use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::tests_export::fields;
use super::tests_plugin_export::top;
use crate::VectorcraftApp;
use crate::i18n::LangExt as _;

#[path = "tests_plugin_popup_sliders.rs"]
mod popup;

include!("../../../ui-egui/src/tests/support/dialogs/tests_plugin_fields.rs");

/// The dialog of plug-in `id` in a window running whole app frames.
fn harness(id: &str) -> Harness {
    harness_of(id, &manifest(id))
}

#[test]
fn visible_when_shows_a_parameter_only_while_its_condition_holds() {
    let id = "test.ui.fields.visible";
    let mut h = harness(id);
    set(&mut h, "pattern", json!("dots")).unwrap();
    assert!(set(&mut h, "spacing", json!(1.0)).is_err() && set(&mut h, "angles", json!([10])).is_err(), "dots have no line spacing");
    set(&mut h, "outline", json!(false)).unwrap();
    assert!(set(&mut h, "width", json!(1.0)).is_err(), "without an outline, no width");
    set(&mut h, "pattern", json!("crosshatch")).unwrap();
    assert!(set(&mut h, "spacing", json!(1.0)).is_ok());
    // A hidden parameter still goes to the plug-in: the preview runs with every value.
    assert_eq!(fields(h.state())["width"], json!(0.5));
    remove(&mut h, id);
}

#[test]
fn a_hosted_plug_in_dialog_applies_a_saved_parameter_preset() {
    let id = "test.ui.fields.preset";
    let mut h = harness(id);
    let values = Map::from_iter([("pattern".into(), json!("dots"))]);
    h.state_mut().ui.plugin_presets.entry(format!("plugin/{id}")).or_default().insert("Dots".into(), values);
    // Reopen so the host builds the picker from the preferences.
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    h.run_steps(2);
    assert_eq!(fields(h.state())["pattern"], "lines");
    set(&mut h, "preset", json!("Dots")).unwrap();
    assert_eq!(fields(h.state())["pattern"], "dots");
    assert_eq!(fields(h.state())["preset"], "Dots");
    remove(&mut h, id);
}

/// The color that the row `tint` of the open dialog was given, with its hex code, and null for a row that holds a hex code.
fn given_tint(app: &VectorcraftApp) -> Value {
    use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog};
    let dialog = top(app).unwrap();
    app.dialogs().unwrap().with(|host| match host.get_mut_by_id::<HostedParamDialog>(dialog).unwrap().fields().get("__tintGiven") {
        Some(FieldValue::Json(given)) => given.clone(),
        other => panic!("the color that the row was given: {other:?}"),
    })
}

/// A preset with the values that the dialog opened on is the current one. Chosen after another field was edited, it puts
/// its hex code in the place of the color object that the dialog opened with.
#[test]
fn a_preset_chosen_after_an_edit_replaces_the_color_object_of_the_dialog() {
    let id = "test.ui.fields.preset_object";
    let _guard = LayoutFixtureGuard::new(id);
    let red = json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0});
    let params = json!({"tint": {"type": "color", "default": red}, "flip": {"type": "bool", "default": false}});
    let manifest = json!({"id": id, "name": "Tint Test", "version": "1", "kind": "filter", "params": params}).to_string();
    let mut h = installed_harness(&manifest);
    let values = Map::from_iter([("tint".to_owned(), json!("#ff0000")), ("flip".to_owned(), json!(false))]);
    h.state_mut().ui.plugin_presets.entry(format!("plugin/{id}")).or_default().insert("Red".into(), values);
    h.state_mut().run("plugin.dialog", json!({"id": id})).unwrap();
    h.run_steps(2);
    assert_eq!(fields(h.state())["preset"], "Red");
    assert_eq!(given_tint(h.state())["hex"], "#ff0000", "the dialog holds the color object");
    set(&mut h, "flip", json!(true)).unwrap();
    set(&mut h, "preset", json!("Red")).unwrap();
    assert_eq!(fields(h.state())["flip"], false);
    assert_eq!(given_tint(h.state()), Value::Null, "the row holds the hex code of the preset");
    assert_eq!(fields(h.state())["preset"], "Red");
}

/// A saved preset whose values the current manifest rejects is not applied, and the row menu in the open Preset list
/// still renames and deletes it.
#[test]
fn an_incompatible_parameter_preset_is_renamed_and_deleted_from_the_preset_list() {
    use crate::tests::panel_harness::Panel;
    let id = "test.ui.fields.preset_stale";
    let _guard = LayoutFixtureGuard::new(id);
    let key = format!("plugin/{id}");
    for (command, left) in [("Rename…", vec!["Fresh"]), ("Delete", vec![])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let wasm = wat::parse_str(tpl::module(&manifest(id), tpl::ECHO, "", 1)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
        let stale = Map::from_iter([("pattern".into(), json!("removed"))]);
        app.ui.plugin_presets.entry(key.clone()).or_default().insert("Old Dots".into(), stale.clone());
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 800.0));
        panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
        panel.frame();
        panel.click("Preset");
        panel.secondary_click("Old Dots");
        panel.click_menu_item(command);
        if command == "Rename…" {
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("Fresh");
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        }
        panel.frame();
        let app = panel.app();
        assert_eq!(fields(&app)["pattern"], "lines", "{command}: the rejected values are not applied");
        let saved: Vec<_> = app.ui.plugin_presets.get(&key).into_iter().flatten().map(|(name, values)| (name.as_str(), values)).collect();
        let left: Vec<_> = left.into_iter().map(|name| (name, &stale)).collect();
        assert_eq!(saved, left, "{command} reaches the saved presets and keeps their values");
    }
}

/// New… keeps a color as the hex the dialog shows, not in the numbers of the RGB space active then, and the Preset field
/// names the new preset, also when the picked color was finer than the 8 bits a channel that were saved. A CMYK color
/// that nobody edited is saved with its inks, and the dialog keeps an RGB color object that nobody edited, also when
/// another preset already holds the same values.
#[test]
fn a_new_parameter_preset_keeps_its_color_as_hex_and_is_the_current_one() {
    use crate::tests::panel_harness::Panel;
    let id = "test.ui.fields.preset_color";
    let _guard = LayoutFixtureGuard::new(id);
    let ink = json!({"model": "cmyk", "c": 0.0, "m": 1.0, "y": 0.5, "k": 0.25});
    let red = json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0});
    let params = json!({"tint": {"type": "color", "default": red}, "ink": {"type": "color", "default": ink}});
    let manifest = json!({"id": id, "name": "Tint Test", "version": "1", "kind": "filter", "params": params}).to_string();
    for (picked, hex, same) in [(Some([0.5037, 0.2, 0.0]), "#803300", false), (None, "#ff0000", false), (None, "#ff0000", true)] {
        let case = format!("{hex}, another preset with the same values: {same}");
        let saved = Map::from_iter([("tint".to_owned(), json!(hex)), ("ink".to_owned(), ink.clone())]);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        if same {
            app.ui.plugin_presets.entry(format!("plugin/{id}")).or_default().insert("Earlier".into(), saved.clone());
        }
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let wasm = wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 800.0));
        panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
        panel.frame();
        let opened = given_tint(&panel.app());
        assert_eq!(opened["hex"], "#ff0000", "the dialog holds the color object");
        if let Some(color) = picked {
            super::tests_export::set(&mut panel.app(), "tint", json!(color));
        }
        panel.click("New…");
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("Rust");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        let app = panel.app();
        assert_eq!(app.ui.plugin_presets.get(&format!("plugin/{id}")).and_then(|presets| presets.get("Rust")), Some(&saved), "{case}");
        assert_eq!(fields(&app)["preset"], "Rust", "the new preset is the current one: {case}");
        assert_eq!(given_tint(&app), if picked.is_some() { Value::Null } else { opened }, "{case}");
    }
}

#[test]
fn a_declared_preset_parameter_keeps_its_existing_field() {
    let id = "test.ui.fields.preset_key";
    let manifest =
        format!(r#"{{"id":"{id}","name":"Preset Key","version":"1","kind":"filter","params":{{"preset":{{"type":"bool","default":false}}}}}}"#);
    let mut h = harness_of(id, &manifest);
    set(&mut h, "preset", json!(true)).unwrap();
    assert_eq!(fields(h.state())["preset"], true);
    remove(&mut h, id);
}

/// The URLs the last frame asked egui to open.
fn opened(h: &Harness) -> Vec<String> {
    // PLAN: assumed `Harness::output()` gives the last frame's `FullOutput`.
    h.output()
        .platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_help_button_opens_the_parameter_s_page() {
    let id = "test.ui.fields.help";
    let mut h = harness(id);
    // The window's Help menu has the button's name too: look inside the dialog.
    let press = |h: &mut Harness| {
        {
            let dialog = h.get_by_role(egui::accesskit::Role::Dialog);
            assert_eq!(dialog.query_all_by_label("Help").count(), 1, "only Spacing has a page");
            dialog.get_by_label("Help").click();
        }
        // The click asks for the page in one frame, and the next frame's tick opens it.
        h.step();
        h.step();
    };
    press(&mut h);
    assert_eq!(opened(&h), ["https://example.org/params/spacing"]);
    // Automation can't send the person's browser anywhere: the press while a control request is answered.
    h.state_mut().ui.answering_control = true;
    press(&mut h);
    h.state_mut().ui.answering_control = false;
    assert!(opened(&h).is_empty(), "nothing opened for automation");
    remove(&mut h, id);
}

/// The width of every path in the active document together, in points.
fn paths_width(app: &VectorcraftApp) -> Option<f64> {
    let doc = &app.session.doc().ok()?.doc;
    let mut ids = Vec::new();
    doc.walk(|n| {
        if n.path_data().is_some() {
            ids.push(n.id);
        }
    });
    doc.bounds_of(&ids, false).map(|r| r.x1 - r.x0)
}

/// Values typed and clicked in a plug-in's dialog reach the plug-in: a check box shows the row
/// whose `visibleWhen` it meets, the number typed there previews on the canvas, and OK runs the
/// filter with it as one undo step.
#[test]
fn typed_plugin_values_show_rows_and_reach_the_preview_and_the_run() {
    use crate::tests::panel_harness::Panel;
    let id = "test.ui.fields.typed";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Typed Values","version":"1","kind":"filter","params":{{
        "grow":{{"type":"bool","default":false,"label":"Grow"}},
        "n":{{"type":"int","min":0,"max":10,"default":3,"label":"Count","visibleWhen":{{"grow":[true]}}}}}}}}"#
    );
    // A 30 pt wide triangle when the filter is given `n` 7, a 50 pt square otherwise.
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    let square = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[50,0]},{"p":[50,50]},{"p":[0,50]}]}]}}]}"#;
    let wasm = wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""n":7"#, triangle, square)).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.app().run("plugin.dialog", json!({"id": id})).unwrap();
    panel.frame();
    panel.frame();
    assert!(!panel.shows("Count"), "Count is hidden while Grow is off");
    panel.click("Grow");
    panel.frame();
    assert_eq!(fields(&panel.app())["grow"], json!(true), "the click reaches the dialog's values");
    assert!(panel.shows("Count"), "checking Grow shows Count");
    panel.click("Count");
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text("7");
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
    panel.frame();
    let typed = fields(&panel.app())["n"].clone();
    let previewed = paths_width(&panel.app());
    let undo = panel.app().session.doc().unwrap().history.undo.len();
    panel.click("OK");
    panel.frame();
    panel.frame();
    let (closed, steps, ran) = {
        let app = panel.app();
        (!app.any_dialog_open(), app.session.doc().unwrap().history.undo.len(), paths_width(&app))
    };
    panel.app().run("plugin.remove", json!({"id": id})).unwrap();
    assert_eq!(typed.as_f64(), Some(7.0), "the typed count reaches the dialog's values");
    assert_eq!(previewed, Some(30.0), "the typed count previewed");
    assert!(closed, "OK closed the dialog");
    assert_eq!(steps, undo + 1, "one undo step");
    assert_eq!(ran, Some(30.0), "the filter ran with the typed count");
}

/// Even a failing regression must remove its process-wide fixture and restore the test thread's language.
struct LayoutFixtureGuard {
    id: &'static str,
    lang: crate::i18n::Lang,
}

impl LayoutFixtureGuard {
    fn new(id: &'static str) -> Self {
        let lang = crate::i18n::current();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        Self { id, lang }
    }
}

impl Drop for LayoutFixtureGuard {
    fn drop(&mut self) {
        vectorcraft_plugins::registry::remove(self.id);
        crate::i18n::set_current(self.lang);
    }
}

/// Bounds of a uniquely named control, scoped to the plug-in's dialog.
fn control_rect(h: &Harness, role: egui::accesskit::Role, label: &str) -> egui::Rect {
    let dialog = h.get_by_role(egui::accesskit::Role::Dialog);
    let controls: Vec<_> =
        dialog.query_all_by_role(role).filter(|node| node.accesskit_node().label().is_some_and(|name| name.trim_end_matches(':') == label)).collect();
    assert_eq!(controls.len(), 1, "one {role:?} named {label}");
    let rect = controls[0].rect();
    assert!(rect.is_positive(), "{label} has a visible hit area");
    rect
}

fn shows_field(h: &Harness, label: &str) -> bool {
    h.get_by_role(egui::accesskit::Role::Dialog).query_all_by_label_contains(label).next().is_some()
}

fn click_tab(h: &mut Harness, label: &str) {
    use egui::accesskit::Role;
    h.get_by_role(Role::Dialog).get_by_role_and_label(Role::Tab, label).click();
    h.run_steps(4);
}

#[test]
fn plugin_tabs_switch_fields_keep_shared_rows_and_preserve_values_when_relabelled() {
    use egui::accesskit::Role;
    let id = "test.ui.fields.tabs";
    let _guard = LayoutFixtureGuard::new(id);
    // Tab names deliberately appear in reverse alphabetical order, with a shared row
    // declared between tabbed fields. The same group name can occur in both tabs.
    let manifest = r#"{"id":"test.ui.fields.tabs","name":"Tabbed Filter","version":"1","kind":"filter","params":{
        "depth":{"type":"int","min":1,"max":20,"default":3,"label":"Depth","tab":"Zebra","group":"Shape"},
        "shared":{"type":"bool","default":false,"label":"Include detail"},
        "width":{"type":"int","min":1,"max":20,"default":4,"label":"Width","tab":"Alpha","group":"Shape"},
        "detail":{"type":"bool","default":false,"label":"Fine detail","tab":"Zebra","group":"Shape",
                  "visibleWhen":{"shared":[true]}}},
        "translations":{"de":{"tabs":{"Zebra":"Streifen","Alpha":"Breite"},
        "groups":{"Shape":"Form"},"params":{"width":{"label":"Abstand"},"shared":{"label":"Details einbeziehen"}}}}}"#;
    let mut h = harness_of(id, manifest);
    h.state_mut().session.prefs.interface_language = "en".into();
    h.run_steps(4);
    let first = control_rect(&h, Role::Tab, "Zebra");
    let second = control_rect(&h, Role::Tab, "Alpha");
    assert!(first.right() <= second.left(), "tabs follow declaration order");
    assert!(shows_field(&h, "Depth") && !shows_field(&h, "Width"));
    assert!(!shows_field(&h, "Fine detail"));
    let shared = control_rect(&h, Role::CheckBox, "Include detail");
    assert!(shared.bottom() <= first.top(), "shared rows precede the tab strip");
    set(&mut h, "depth", json!(8)).unwrap();
    h.get_by_role(Role::Dialog).get_by_label("Include detail").click();
    h.run_steps(4);
    assert!(shows_field(&h, "Fine detail"));
    set(&mut h, "detail", json!(true)).unwrap();

    click_tab(&mut h, "Alpha");
    assert!(shows_field(&h, "Width") && !shows_field(&h, "Depth") && !shows_field(&h, "Fine detail"));
    assert!(shows_field(&h, "Include detail"));
    set(&mut h, "width", json!(12)).unwrap();

    h.state_mut().session.prefs.interface_language = crate::i18n::Lang::from_code("de").unwrap().code().into();
    h.run_steps(4);
    control_rect(&h, Role::Tab, "Streifen");
    control_rect(&h, Role::Tab, "Breite");
    assert!(shows_field(&h, "Abstand") && !shows_field(&h, "Depth"), "relabeling keeps the selected tab");
    assert!(shows_field(&h, "Details einbeziehen") && shows_field(&h, "Form"));
    click_tab(&mut h, "Streifen");
    assert!(shows_field(&h, "Depth") && shows_field(&h, "Fine detail") && !shows_field(&h, "Abstand"));
    let values = fields(h.state());
    h.state_mut().session.prefs.interface_language = "en".into();
    h.run_steps(4);
    remove(&mut h, id);
    assert_eq!(values["depth"].as_f64(), Some(8.0));
    assert_eq!(values["width"].as_f64(), Some(12.0));
    assert_eq!(values["shared"], true);
    assert_eq!(values["detail"], true);
}

#[test]
fn plugin_paired_fields_wrap_and_do_not_pair_with_another_row_when_hidden() {
    use egui::accesskit::Role;
    let id = "test.ui.fields.pair";
    let _guard = LayoutFixtureGuard::new(id);
    let manifest = r#"{"id":"test.ui.fields.pair","name":"Paired Filter","version":"1","kind":"filter","params":{
        "show":{"type":"bool","default":true,"label":"Enable Y"},
        "x":{"type":"int","min":0,"max":100,"default":10,"label":"Horizontal offset","tab":"Position","besideNext":true},
        "y":{"type":"int","min":0,"max":100,"default":20,"label":"Vertical offset","tab":"Position","visibleWhen":{"show":[true]}},
        "count":{"type":"int","min":1,"max":100,"default":3,"label":"Copies","tab":"Position"}}}"#;
    let mut h = harness_of(id, manifest);
    let reveal_copies = |h: &mut Harness| {
        let dialog = h.get_by_role(Role::Dialog);
        let copies = dialog
            .query_all_by_role(Role::SpinButton)
            .find(|node| node.accesskit_node().label().is_some_and(|name| name.trim_end_matches(':') == "Copies"))
            .expect("Copies is present in the form");
        copies.scroll_to_me();
        h.run_steps(4);
        let drawn = crate::tests_labels::painted_shapes(&h.output().shapes).into_iter().any(|(shape, transform, clip)| {
            let egui::Shape::Text(label) = shape else { return false };
            label.galley.text().trim_end_matches(':') == "Copies" && clip.contains_rect(transform * label.visual_bounding_rect())
        });
        assert!(drawn, "Copies is visible in the form");
    };
    let bounds = |h: &mut Harness| {
        reveal_copies(h);
        (
            control_rect(h, Role::SpinButton, "Horizontal offset"),
            control_rect(h, Role::SpinButton, "Vertical offset"),
            control_rect(h, Role::SpinButton, "Copies"),
        )
    };
    let (x, y, count) = bounds(&mut h);
    assert!(x.right() <= y.left() && x.top() < y.bottom() && y.top() < x.bottom(), "the pair shares a line: {x:?}, {y:?}");
    assert!(count.top() >= x.bottom().max(y.bottom()), "a third field has its own line");
    set(&mut h, "y", json!(42)).unwrap();
    set(&mut h, "show", json!(false)).unwrap();
    assert!(!shows_field(&h, "Vertical offset"));
    reveal_copies(&mut h);
    let x = control_rect(&h, Role::SpinButton, "Horizontal offset");
    let count = control_rect(&h, Role::SpinButton, "Copies");
    assert!(count.top() >= x.bottom(), "hiding the partner must not pair Copies with Horizontal offset");
    set(&mut h, "show", json!(true)).unwrap();
    let narrow = egui::vec2(300.0, 800.0);
    h.set_size(narrow);
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, narrow));
    h.run_steps(6);
    let (x, y, count) = bounds(&mut h);
    assert!(x.bottom() <= y.top() && y.bottom() <= count.top(), "the pair wraps in a narrow window: {x:?}, {y:?}, {count:?}");
    let dialog = h.get_by_role(Role::Dialog).rect();
    assert!(dialog.contains_rect(x) && dialog.contains_rect(y), "wrapped controls remain inside the dialog");
    set(&mut h, "x", json!(35)).unwrap();
    let values = fields(h.state());
    remove(&mut h, id);
    assert_eq!(values["x"].as_f64(), Some(35.0));
    assert_eq!(values["y"].as_f64(), Some(42.0), "hiding and wrapping retain the partner's value");
}

#[test]
fn plugin_command_dialog_uses_its_own_tabs_and_fields() {
    let id = "test.ui.fields.command_tabs";
    let _guard = LayoutFixtureGuard::new(id);
    let manifest = r#"{"id":"test.ui.fields.command_tabs","name":"Command Tabs","version":"1","api":2,"kind":"filter",
        "params":{"main":{"type":"bool","label":"Filter only"}},
        "commands":[{"id":"adjust","label":"Adjust","params":{
            "inside":{"type":"bool","default":false,"label":"Inside","tab":"Interior"},
            "outside":{"type":"bool","default":false,"label":"Outside","tab":"Exterior"}}}]}"#;
    let mut h = installed_harness(manifest);
    crate::menus::invoke(h.state_mut(), &format!("plugin.{id}.adjust"), json!({}));
    h.run_steps(4);
    assert!(shows_field(&h, "Inside") && !shows_field(&h, "Outside") && !shows_field(&h, "Filter only"));
    h.get_by_role(egui::accesskit::Role::Dialog).get_by_label("Inside").click();
    h.run_steps(4);
    click_tab(&mut h, "Exterior");
    assert!(shows_field(&h, "Outside") && !shows_field(&h, "Inside"));
    h.get_by_role(egui::accesskit::Role::Dialog).get_by_label("Outside").click();
    h.run_steps(4);
    click_tab(&mut h, "Interior");
    let values = fields(h.state());
    remove(&mut h, id);
    assert_eq!(values["inside"], true);
    assert_eq!(values["outside"], true);
}

#[test]
fn plugin_effect_tabs_preview_and_confirm_values_from_every_tab() {
    let id = "test.ui.fields.effect_tabs";
    let _guard = LayoutFixtureGuard::new(id);
    let manifest = r#"{"id":"test.ui.fields.effect_tabs","name":"Tabbed Effect","version":"1","kind":"effect",
        "params":{
            "enabled":{"type":"bool","default":false,"label":"Enable detail"},
            "depth":{"type":"int","min":1,"max":20,"default":3,"label":"Depth","tab":"Shape"},
            "width":{"type":"int","min":1,"max":20,"default":4,"label":"Width","tab":"Detail"}}}"#;
    let mut h = installed_harness(manifest);
    h.state_mut().session.prefs.interface_language = "en".into();
    let node = h.state_mut().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let undo = h.state().session.doc().unwrap().history.undo.len();
    h.state_mut().run("effect.dialog", json!({"effect": vectorcraft_plugins::effect::effect_id(id)})).unwrap();
    h.run_steps(4);
    assert!(shows_field(&h, "Depth") && !shows_field(&h, "Width"));
    assert!(shows_field(&h, "Enable detail"));
    set(&mut h, "depth", json!(8)).unwrap();
    // Automation can edit an inactive tab before the user visits it.
    set(&mut h, "width", json!(12)).unwrap();
    click_tab(&mut h, "Detail");
    assert!(shows_field(&h, "Width") && !shows_field(&h, "Depth"));
    assert!(shows_field(&h, "Enable detail"));
    set(&mut h, "enabled", json!(true)).unwrap();
    set(&mut h, "preview", json!(true)).unwrap();
    let stored = |h: &Harness| h.state().session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(node)).unwrap().appearance.effects[0].params.clone();
    let expected = json!({"enabled":true,"depth":8,"width":12});
    assert_eq!(stored(&h), expected, "preview includes both tabs");
    let dialog = top(h.state()).unwrap();
    h.state().dialogs().unwrap().with(|host| host.confirm_by_id(&h.ctx, dialog));
    h.run_steps(4);
    assert!(!h.state().any_dialog_open());
    assert_eq!(stored(&h), expected, "confirmation includes both tabs");
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
}
