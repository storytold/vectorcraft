//! WebAssembly plug-ins in the UI (#121): Object › Plug-ins and Effect › Plug-ins, the generated
//! filter dialog with its live preview, plug-in effects in the effect dialog, and installing
//! `.wasm` files through File › Open.

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat as tpl;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::i18n::LangExt as _;
use crate::{VectorcraftApp, dialogs, io, menus};

include!("../../../ui-egui/src/tests/support/tests/plugins.rs");

const DESATURATE: &[u8] = include_bytes!("../../../plugins/tests/fixtures/desaturate.wasm");
const DESATURATE_ID: &str = "org.vectorcraft.example.desaturate";

/// Sets `field` of the top dialog as `ui.dialog.set` does.
fn set_field(h: &mut Window, field: &str, value: Value) -> Result<(), String> {
    let (ctx, id) = (h.ctx.clone(), top(h.state()).ok_or("no dialog is open")?);
    h.state().dialogs().ok_or("no dialog host")?.with(|host| host.set_json_field(&ctx, id, field, value))
}

fn fill_rgb(app: &VectorcraftApp, id: vectorcraft_doc::NodeId) -> [f32; 3] {
    app.session.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().unwrap().to_rgb_uncalibrated()
}

#[test]
fn plugins_are_listed_in_the_object_and_effect_menus() {
    let mut app = app();
    let before = menus::plugin_revision();
    io::open_bytes(&mut app, "desaturate.wasm", DESATURATE, None).unwrap();
    let effect = tpl::module(&tpl::manifest("test.ui.echo", "effect", r#"{"wiggle":{"type":"bool"}}"#), tpl::ECHO, "", 1);
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(effect).unwrap())})).unwrap();
    assert_ne!(menus::plugin_revision(), before, "the native menu is rebuilt");
    let entries = menus::menu_entries(&app);
    let filter = entry(&entries, &["Object", "Plug-ins"], "Desaturate…").expect("filter listed");
    assert_eq!((filter.command.as_deref(), &filter.params), (Some("plugin.dialog"), &json!({"id": DESATURATE_ID})));
    assert!(entry(&entries, &["Object", "Plug-ins"], "Install Plug-in…").is_some());
    assert!(entry(&entries, &["Object", "Plug-ins"], "Reload Plug-ins").is_some());
    let fx = entry(&entries, &["Effect", "Plug-ins"], "Test test.ui.echo…").expect("effect listed");
    assert_eq!((fx.command.as_deref(), &fx.params), (Some("effect.dialog"), &json!({"effect": "plugin.test.ui.echo"})));
    // Menu clicks on items with params don't turn into the generic parameter dialog.
    assert_eq!(menus::click_target("Desaturate…", "plugin.dialog", &filter.params).0, "plugin.dialog");
    // Their names are the plug-ins' own, not interface text a language catalog has to cover (they
    // are installed for the whole test run, while the catalog tests run).
    let strings = menus::menu_strings();
    for name in ["Desaturate…", "Test test.ui.echo…"] {
        assert!(!strings.contains(name), "{name} is a menu string to translate");
    }
}

#[test]
fn filter_dialog_previews_and_commits_one_undo_step() {
    let mut app = app();
    app.canvas.worker_started = true; // Canvas uploads finish within the frame being asserted.
    let mut h = window(app);
    h.state_mut().run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(DESATURATE)})).unwrap();
    let id = red_rect(h.state_mut());
    let undo = h.state().session.doc().unwrap().history.undo.len();
    menus::invoke(h.state_mut(), "plugin.dialog", json!({"id": DESATURATE_ID}));
    step(&mut h);
    assert!(top(h.state()).is_some(), "dialog open");
    assert_eq!(fields(h.state())["amount"], json!(100.0));
    // A click in the visible slider must reach the same values the live preview reads.
    use egui_kittest::kittest::Queryable as _;
    // Let the modal finish its opening placement before reading a widget's screen bounds.
    for _ in 0..3 {
        step(&mut h);
    }
    let at = h.get_by_role(egui::accesskit::Role::Dialog).get_by_role(egui::accesskit::Role::Slider).rect().center();
    h.input_mut().events.push(egui::Event::PointerMoved(at));
    step(&mut h);
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        });
        step(&mut h);
    }
    let clicked = fields(h.state());
    assert!(clicked["amount"].as_f64().is_some_and(|amount| amount > 0.0 && amount < 100.0), "slider at {at:?}: {clicked}");
    // Agents set fields like `ui.dialog.set` does; the frame previews them.
    set_field(&mut h, "amount", json!(50)).unwrap();
    step(&mut h);
    assert!(h.state().session.in_interaction(), "previewing");
    let [r, g, b] = fill_rgb(h.state(), id);
    for (got, want) in [(r, 0.6063), (g, 0.1063), (b, 0.1063)] {
        assert!((got - want).abs() < 1e-4, "half desaturated on the canvas: {r} {g} {b}");
    }
    step(&mut h);
    let (shown, _) = h.state().canvas.shown.as_ref().expect("a rendered canvas frame");
    let shown_fill = shown.node(id).unwrap().appearance.fill_paint().color().unwrap().to_rgb_uncalibrated();
    assert_eq!(shown_fill, fill_rgb(h.state(), id), "the canvas showed the preview before OK");
    answer(&mut h, true);
    assert!(top(h.state()).is_none());
    let st = h.state().session.doc().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    assert_eq!(st.history.undo.last().unwrap().label, "Desaturate");
    // Cancel rolls the preview back.
    menus::invoke(h.state_mut(), "plugin.dialog", json!({"id": DESATURATE_ID}));
    step(&mut h);
    let previewed = fill_rgb(h.state(), id);
    answer(&mut h, false);
    assert_ne!(fill_rgb(h.state(), id), previewed);
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
    // With params, the menu command runs at once.
    h.state_mut().run("plugin.dialog", json!({"id": DESATURATE_ID, "params": {"amount": 100}})).unwrap();
    let [r, g, b] = fill_rgb(h.state(), id);
    assert!((r - g).abs() < 1e-6 && (g - b).abs() < 1e-6);
    assert!(h.state_mut().run("plugin.dialog", json!({"id": "test.ui.missing"})).is_err());
}

#[test]
fn plugin_effects_open_the_effect_dialog_with_their_schema() {
    let mut h = window(app());
    let src =
        tpl::module(&tpl::manifest("test.ui.fx", "effect", r#"{"mode":{"type":"choice","options":["a","b"],"default":"b"}}"#), tpl::ECHO, "", 1);
    h.state_mut().run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap())})).unwrap();
    let id = red_rect(h.state_mut());
    h.state_mut().run("effect.dialog", json!({"effect": "plugin.test.ui.fx"})).unwrap();
    step(&mut h);
    assert_eq!(fields(h.state())["mode"], json!("b"));
    answer(&mut h, true);
    let fx = &h.state().session.doc().unwrap().doc.node(id).unwrap().appearance.effects;
    assert_eq!((fx[0].id.as_str(), &fx[0].params), ("plugin.test.ui.fx", &json!({"mode": "b"})));
    assert_eq!(crate::panels::appearance::effect_label("plugin.test.ui.fx"), "Test test.ui.fx");
    // Editing it again starts from its values.
    h.state_mut().run("effect.dialog", json!({"effect": "plugin.test.ui.fx", "index": 0})).unwrap();
    step(&mut h);
    assert_eq!(fields(h.state())["mode"], json!("b"));
    answer(&mut h, false);
}

/// A filter at API level 2 named `name` whose commands are `commands` (a JSON list).
fn placing_plugin(id: &str, name: &str, commands: &str) -> String {
    placing_kind(id, name, "filter", commands)
}

/// A plug-in of `kind` at API level 2 named `name` whose commands are `commands` (a JSON list).
fn placing_kind(id: &str, name: &str, kind: &str, commands: &str) -> String {
    let manifest = format!(r#"{{"id":"{id}","name":"{name}","api":2,"version":"1","kind":"{kind}","commands":{commands}}}"#);
    vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap())
}

/// A command whose manifest's `menu` names another menu is listed there, after the built-in item
/// `after` names or at the end of the menu, with its plug-in's name after its label, and not in its
/// plug-in's submenu; one with no `menu` stays there. Commands of two plug-ins at the same spot are
/// listed in plug-in id order whichever was installed first. Keyboard Shortcuts and the command
/// palette list it under its menu, and removing its plug-in takes it out of every menu.
#[test]
fn a_plugin_command_is_placed_in_the_menu_its_manifest_names() {
    let mut app = app();
    let (ant, bee) = ("test.ui.place.ant", "test.ui.place.bee");
    let low = |id: &str| vectorcraft_engine::cmd::plugin::command_id(id, "low");
    // Bee is installed first; Ant's id sorts first.
    let bee_commands = r#"[{"id":"low","label":"Low Area","menu":{"path":["Select"],"after":"Inverse"}},
        {"id":"tail","label":"Tail","menu":{"path":["Select"],"after":"No Such Item"}}]"#;
    app.run("plugin.install", json!({"dataBase64": placing_plugin(bee, "Bee", bee_commands)})).unwrap();
    let ant_commands = r#"[{"id":"low","label":"Low Area","menu":{"path":["Select"],"after":"Inverse…"},"params":{"area":{"type":"number","min":0,"max":100,"default":4}}},
        {"id":"same","label":"Same Area","menu":{"path":["Select","Same"]}},
        {"id":"lost","label":"Lost Anchor","menu":{"path":["Select"],"after":"No Such Item"}},
        {"id":"end","label":"End","menu":{"path":["Select"]}},
        {"id":"edges","label":"Edges","menu":{"path":["View"],"after":"Show Edges"}},
        {"id":"stay","label":"Stay"}]"#;
    app.run("plugin.install", json!({"dataBase64": placing_plugin(ant, "Ant", ant_commands)})).unwrap();

    let entries = menus::menu_entries(&app);
    let select: Vec<&menus::MenuEntry> = entries.iter().filter(|e| e.path == ["Select"]).collect();
    let at = |command: &str| select.iter().position(|e| e.command.as_deref() == Some(command));
    let inverse = at("select.inverse").expect("Inverse is listed");
    assert_eq!((at(&low(ant)), at(&low(bee))), (Some(inverse + 1), Some(inverse + 2)), "after Inverse, Ant's before Bee's");
    assert_eq!(select[inverse + 1].label, "Low Area (Ant)…", "the item names its plug-in");
    assert_eq!(select[inverse + 2].label, "Low Area (Bee)");
    // An `after` that names no item means the end of the menu, as no `after` does, and the end keeps
    // plug-in id order and then manifest order too.
    let command = vectorcraft_engine::cmd::plugin::command_id;
    let lost = command(ant, "lost");
    let tail = [at(&lost), at(&command(ant, "end")), at(&command(bee, "tail"))];
    let n = select.len();
    assert_eq!(tail, [Some(n - 3), Some(n - 2), Some(n - 1)], "Ant's two, then Bee's, at the end");
    let same = vectorcraft_engine::cmd::plugin::command_id(ant, "same");
    assert!(entry(&entries, &["Select", "Same"], "Same Area (Ant)").is_some_and(|e| e.command.as_deref() == Some(same.as_str())));
    assert!(menus::menu_strings().contains("Same"), "Select › Same is still a built-in submenu");
    // An item that switches between two labels is matched by either of them.
    let view: Vec<&menus::MenuEntry> = entries.iter().filter(|e| e.path == ["View"]).collect();
    let edges = view.iter().position(|e| e.command.as_deref() == Some("view.edges")).expect("Hide Edges is listed");
    assert_eq!(view.get(edges + 1).and_then(|e| e.command.clone()), Some(command(ant, "edges")), "after the edges toggle");

    // Each placed command is in one menu only; Stay is still in Ant's submenu.
    for command in [low(ant), low(bee), same.clone(), lost.clone()] {
        assert_eq!(entries.iter().filter(|e| e.command.as_deref() == Some(command.as_str())).count(), 1, "{command}");
    }
    assert!(entry(&entries, &["Object", "Plug-ins", "Ant"], "Stay").is_some());
    let bee_item = entry(&entries, &["Object", "Plug-ins"], "Bee").expect("Bee is a plain item again: all its commands are placed");
    assert_eq!(bee_item.command.as_deref(), Some("plugin.dialog"));

    let listed = crate::shortcut_editor::entry(&low(ant)).expect("in Keyboard Shortcuts");
    assert_eq!((listed.label.as_str(), listed.group.as_str()), ("Low Area (Ant)", "Select"));
    assert!(crate::palette::items().iter().any(|(name, id)| *id == low(bee) && name.ends_with("Low Area (Bee)")), "in the command palette");

    app.run("plugin.remove", json!({"id": ant})).unwrap();
    let entries = menus::menu_entries(&app);
    assert!(entries.iter().all(|e| e.command.as_deref().is_none_or(|c| !c.starts_with("plugin.test.ui.place.ant."))), "Ant's commands are gone");
    assert!(entries.iter().any(|e| e.path == ["Select"] && e.command.as_deref() == Some(low(bee).as_str())));
    app.run("plugin.remove", json!({"id": bee})).unwrap();
    assert!(menus::menu_entries(&app).iter().all(|e| e.command.as_deref() != Some(low(bee).as_str())));
    assert!(crate::shortcut_editor::entries().iter().all(|e| e.key != low(bee)));
}

/// Commands placed after an item that switches between two labels are one spot whichever label
/// their `after` names: they keep manifest order within a plug-in and plug-in id order across
/// plug-ins.
#[test]
fn both_labels_of_a_switching_item_are_one_spot() {
    let mut app = app();
    let (ape, bat) = ("test.ui.place.ape", "test.ui.place.bat");
    let command = vectorcraft_engine::cmd::plugin::command_id;
    let ape_commands = r#"[{"id":"first","label":"First","menu":{"path":["View"],"after":"Hide Bounding Box"}},
        {"id":"second","label":"Second","menu":{"path":["View"],"after":"Show Bounding Box"}}]"#;
    let bat_commands = r#"[{"id":"third","label":"Third","menu":{"path":["View"],"after":"Hide Bounding Box"}}]"#;
    // Bat is installed first; Ape's id sorts first.
    app.run("plugin.install", json!({"dataBase64": placing_plugin(bat, "Bat", bat_commands)})).unwrap();
    app.run("plugin.install", json!({"dataBase64": placing_plugin(ape, "Ape", ape_commands)})).unwrap();

    let entries = menus::menu_entries(&app);
    let view: Vec<&menus::MenuEntry> = entries.iter().filter(|e| e.path == ["View"]).collect();
    let toggle = view.iter().position(|e| e.command.as_deref() == Some("view.boundingBox")).expect("Hide Bounding Box is listed");
    let after: Vec<Option<String>> = (1..=3).map(|i| view.get(toggle + i).and_then(|e| e.command.clone())).collect();
    assert_eq!(after, [Some(command(ape, "first")), Some(command(ape, "second")), Some(command(bat, "third"))]);
    for id in [ape, bat] {
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

/// A live effect whose commands are all placed elsewhere is a single item in Effect › Plug-ins. A
/// filter with the same name placing a command with the same label at the same spot keeps it in its
/// own submenu, so the menu shows that label once. Replaced by a module whose command has no
/// `menu`, the effect's command leaves the menu it was placed in and is listed once, in its
/// submenu.
#[test]
fn placed_commands_of_a_live_effect_and_a_clashing_label() {
    let mut app = app();
    let (eff, twin) = ("test.ui.place.eff", "test.ui.place.twin");
    let command = vectorcraft_engine::cmd::plugin::command_id;
    let placed = r#"[{"id":"low","label":"Low Area","menu":{"path":["Select"],"after":"Inverse"}}]"#;
    app.run("plugin.install", json!({"dataBase64": placing_kind(eff, "Glow", "effect", placed)})).unwrap();
    app.run("plugin.install", json!({"dataBase64": placing_plugin(twin, "Glow", placed)})).unwrap();

    let entries = menus::menu_entries(&app);
    let (low, twin_low) = (command(eff, "low"), command(twin, "low"));
    let in_select: Vec<&menus::MenuEntry> = entries.iter().filter(|e| e.path == ["Select"] && e.label == "Low Area (Glow)").collect();
    assert_eq!(in_select.len(), 1, "the label is listed once");
    assert_eq!(in_select[0].command.as_deref(), Some(low.as_str()), "the plug-in with the lower id takes the spot");
    let own = entry(&entries, &["Effect", "Plug-ins"], "Glow").expect("the effect is a single item");
    assert!(own.command.as_deref().is_some_and(|c| !vectorcraft_engine::cmd::plugin::is_command_id(c)), "{:?}", own.command);
    assert!(entries.iter().all(|e| e.path != ["Effect", "Plug-ins", "Glow"]), "no submenu is left");
    assert!(entry(&entries, &["Object", "Plug-ins", "Glow"], "Low Area").is_some_and(|e| e.command.as_deref() == Some(twin_low.as_str())));
    let listed = crate::shortcut_editor::entry(&twin_low).expect("in Keyboard Shortcuts");
    assert_eq!((listed.label.as_str(), listed.group.as_str()), ("Low Area", "Object › Plug-ins › Glow"));

    // An item whose two labels share no first word is matched by either label too.
    let global = "test.ui.place.global";
    let after_stop = r#"[{"id":"next","label":"Next","menu":{"path":["Select"],"after":"Stop Global Edit"}}]"#;
    app.run("plugin.install", json!({"dataBase64": placing_plugin(global, "Global", after_stop)})).unwrap();
    let entries = menus::menu_entries(&app);
    let select: Vec<&menus::MenuEntry> = entries.iter().filter(|e| e.path == ["Select"]).collect();
    let toggle = select.iter().position(|e| e.command.as_deref() == Some("select.globalEdit")).expect("Start Global Edit is listed");
    assert_eq!(select.get(toggle + 1).and_then(|e| e.command.clone()), Some(command(global, "next")));
    app.run("plugin.remove", json!({"id": global})).unwrap();

    let unplaced = placing_kind(eff, "Glow", "effect", r#"[{"id":"low","label":"Low Area"}]"#);
    app.run("plugin.install", json!({"dataBase64": unplaced, "replace": true})).unwrap();
    let entries = menus::menu_entries(&app);
    assert_eq!(entries.iter().filter(|e| e.command.as_deref() == Some(low.as_str())).count(), 1, "listed once");
    assert!(entry(&entries, &["Effect", "Plug-ins", "Glow"], "Low Area").is_some(), "back in its submenu");
    assert!(
        entry(&entries, &["Select"], "Low Area (Glow)").is_some_and(|e| e.command.as_deref() == Some(twin_low.as_str())),
        "the filter's takes the spot"
    );
    for id in [eff, twin] {
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

/// Every menu a manifest's `menu` may name is a built-in menu of the menu bar, so a command placed
/// there is never left in its plug-in's submenu while Keyboard Shortcuts lists it under that menu.
#[test]
// test-lint: allow census a place the menu bar lacks is the fault this looks for, whichever place it is
// test-lint: allow only-weak the search walks the menu bar by each segment's title, so a found menu is the named one
fn every_menu_a_plugin_may_name_is_in_the_menu_bar() {
    fn find<'a>(items: &'a [menus::Node], label: &str) -> Option<&'a [menus::Node]> {
        items.iter().find_map(|it| match it {
            menus::Node::Submenu { label: l, children, .. } if l == label => Some(children.as_slice()),
            _ => None,
        })
    }
    let tree = menus::menu_tree();
    for place in vectorcraft_plugins::manifest::MENU_PLACES {
        let (first, rest) = place.split_first().unwrap();
        let mut menu = tree.iter().find(|(title, _)| title == first).map(|(_, items)| items.as_slice());
        for segment in rest {
            menu = menu.and_then(|m| find(m, segment));
        }
        assert!(menu.is_some(), "{place:?} is in the menu bar");
    }
}

/// Every engine command whose menu item switches between two labels is in the engine's
/// `SWITCHING_LABELS`, so a placed plug-in command that reads like its other label stays in its
/// plug-in's submenu without the desktop app too.
#[test]
fn engine_commands_with_two_labels_are_known_to_the_engine() {
    use vectorcraft_engine::cmd::plugin::{SWITCHING_LABELS, other_state};
    for spec in vectorcraft_engine::cmd::command_specs() {
        let switches = menus::DYNAMIC_LABELS.contains(&spec.label)
            && other_state(spec.label).is_some_and(|other| menus::DYNAMIC_LABELS.contains(&other.as_str()));
        assert_eq!(SWITCHING_LABELS.contains(&spec.label), switches, "{} ({})", spec.id, spec.label);
    }
}

#[test]
fn control_plugin_confirmation_reports_failure_and_keeps_fields() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut h = window(app().with_control(rx));
    let id = "test.ui.cmds.control.failure";
    let size = vectorcraft_engine::cmd::plugin::command_id(id, "size");
    let manifest = format!(
        r#"{{"id":"{id}","name":"Retry","kind":"filter","commands":[{{"id":"size","label":"Size","params":{{"by":{{"type":"number","min":0,"max":10,"default":2}}}}}}]}}"#
    );
    let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
    let wasm =
        wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""by":2"#, r#"{"error":"Choose another size"}"#, triangle)).unwrap();
    h.state_mut().run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    red_rect(h.state_mut());
    for (method, params) in [
        ("ui.menu.invoke", json!({"command": size, "params": {}})),
        ("engine.execute", json!({"command": "ui.paramDialog", "params": {"command": size, "params": {}}})),
    ] {
        let undo = h.state().session.doc().unwrap().history.undo.len();
        assert_eq!(control(&mut h, &tx, method, params)["ok"], true);
        let dialog = top(h.state()).unwrap();
        let r = control(&mut h, &tx, "ui.dialog.confirm", json!({"dialog": "top"}));
        assert_eq!(r["ok"], false, "{method}: {r}");
        assert!(r.to_string().contains("Choose another size"), "{r}");
        assert_eq!(top(h.state()), Some(dialog));
        assert_eq!(fields(h.state())["by"], json!(2.0));
        assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo);
        set_field(&mut h, "by", json!(3)).unwrap();
        let r = control(&mut h, &tx, "ui.dialog.confirm", json!({"dialog": "top"}));
        assert_eq!(r["ok"], true, "{r}");
        answer(&mut h, true);
        assert!(top(h.state()).is_none());
        assert!(!h.state().session.in_interaction());
        assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo + 1);
        h.state_mut().run("edit.undo", json!({})).unwrap();
    }
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
}

/// A filter's dialog, and the dialog of its command, previews and runs with the answers that another version of the
/// plug-in, installed meanwhile, still takes: without the one of a parameter it lost, and with a value brought into its
/// new range.
#[test]
fn a_filter_replaced_while_its_dialog_is_open_runs_with_what_it_still_takes() {
    let mut h = window(app());
    let id = "test.ui.cmds.replaced";
    let size = vectorcraft_engine::cmd::plugin::command_id(id, "size");
    let row = |max: u32| json!({"type": "int", "min": 0, "max": max, "default": 2});
    let (wide, narrow) = (json!({"by": row(100), "gone": row(9)}), json!({"by": row(10)}));
    let install = |h: &mut Window, params: &Value| {
        let commands = json!([{"id": "size", "label": "Size", "params": params}]);
        let manifest = json!({"id": id, "name": "Replaced", "kind": "filter", "params": params, "commands": commands}).to_string();
        let triangle = r#"{"objects":[{"path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[5,0]},{"p":[5,5]}]}]}}]}"#;
        let refused = r#"{"error":"Choose another size"}"#;
        let wasm = wat::parse_str(tpl::when_given_else(&manifest, tpl::Given::Params, r#""by":10"#, triangle, refused)).unwrap();
        h.state_mut().run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
    };
    for (command, params) in [("plugin.dialog", json!({"id": id})), (size.as_str(), json!({}))] {
        for preview in [true, false] {
            install(&mut h, &wide);
            let before = red_rect(h.state_mut());
            let undo = h.state().session.doc().unwrap().history.undo.len();
            menus::invoke(h.state_mut(), command, params.clone());
            step(&mut h);
            set_field(&mut h, "preview", json!(preview)).unwrap();
            set_field(&mut h, "by", json!(80)).unwrap();
            step(&mut h);
            install(&mut h, &narrow);
            step(&mut h);
            let previewed = h.state().session.doc().unwrap().doc.node(before).is_none();
            assert_eq!(previewed, preview, "{command}");
            answer(&mut h, true);
            let state = h.state().session.doc().unwrap();
            assert!(state.doc.node(before).is_none(), "{command}, preview {preview}: the triangle replaces the rectangle");
            assert_eq!(state.history.undo.len(), undo + 1, "{command}, preview {preview}");
        }
    }
    h.state_mut().run("plugin.remove", json!({"id": id})).unwrap();
}

/// An action's step can't grant what only a person approves: a played `plugin.install` with `grant`
/// is refused at Accelerated and at Step by Step, and nothing is installed.
#[test]
fn an_action_step_cannot_grant_a_plugin_its_permissions() {
    use crate::panels::actions::tests_support::{action, push_set};
    use crate::panels::actions::{PlaybackSpeed, play};
    let mut app = app();
    let id = "test.ui.approval.action";
    let manifest = format!(r#"{{"id":"{id}","name":"Asks","kind":"filter","permissions":["doc.read"]}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    let step = json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": ["doc.read"]});
    push_set(&mut app, "Test", vec![action("Install", &[("plugin.install", step)])]);
    // The set added after the Default Actions.
    let set = (0..).find(|&i| crate::panels::actions::model::set_name(&app.ui.actions, i).is_none_or(|name| name == "Test")).unwrap_or(0);
    for speed in [PlaybackSpeed::Accelerated, PlaybackSpeed::Step] {
        app.ui.action_playback.speed = speed;
        let e = play(&mut app, set, 0).unwrap_err();
        assert!(e.contains("take effect only in a session started with --allow-plugin-grants"), "{e}");
        assert!(vectorcraft_plugins::registry::get(id).is_none() && vectorcraft_plugins::registry::granted(id).is_none());
    }
}

/// File › Open of a JavaScript plug-in's `.vcplugin` installs it with the script beside it. Without
/// a path (the web file picker), the manifest alone is refused, the error says how the script is
/// given, and nothing is installed.
#[test]
fn opening_a_javascript_manifest_installs_it_with_its_script() {
    let mut app = app();
    let id = "test.ui.js.open";
    let dir = std::env::temp_dir().join(format!("vc-ui-js-open-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({"id": id, "name": "Open JS", "kind": "filter", "runtime": "js", "script": "open.js"}).to_string();
    let path = dir.join("open.vcplugin");
    std::fs::write(&path, &manifest).unwrap();
    std::fs::write(dir.join("open.js"), "function run(input) { return input; }").unwrap();
    let e = io::open_bytes(&mut app, "open.vcplugin", manifest.as_bytes(), None).unwrap_err();
    assert!(e.contains(vectorcraft_plugins::js::SOURCE_RULE), "{e}");
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    io::open_bytes(&mut app, "open.vcplugin", manifest.as_bytes(), Some(path.display().to_string())).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(vectorcraft_plugins::registry::get(id).and_then(|p| p.script().map(str::to_string)).as_deref(), Some("open.js"));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// Opening a JavaScript plug-in's `.vcplugin` by its path installs it through `plugin.install
/// {path}` without the app's file reader reading the manifest first.
#[test]
fn opening_a_javascript_manifest_by_path_does_not_read_it_first() {
    let mut app = app();
    app.services.read = Some(Box::new(|_: &str| Err("the whole file was read".to_string())));
    let id = "test.ui.js.open.path";
    let dir = std::env::temp_dir().join(format!("vc-ui-js-open-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = json!({"id": id, "name": "Open JS by path", "kind": "filter", "runtime": "js", "script": "open.js"}).to_string();
    let path = dir.join("open.vcplugin");
    std::fs::write(&path, &manifest).unwrap();
    std::fs::write(dir.join("open.js"), "function run(input) { return input; }").unwrap();
    let r = io::open_path(&mut app, &path.display().to_string());
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(r, Ok(Value::Null));
    assert_eq!(vectorcraft_plugins::registry::get(id).and_then(|p| p.script().map(str::to_string)).as_deref(), Some("open.js"));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A command placed in another menu shows its label and its plug-in's name in the UI language there
/// and in Keyboard Shortcuts, and the manifest's own text in a language the plug-in does not
/// translate.
#[test]
fn a_placed_plugin_command_shows_the_plugins_translation() {
    let mut app = app();
    let id = "test.ui.translated.placed";
    let manifest = format!(
        r#"{{"id":"{id}","name":"Ridge","api":2,"version":"1","kind":"filter","commands":[{{"id":"low","label":"Low Area","menu":{{"path":["Object","Clipping Mask"]}}}}],"translations":{{"de":{{"name":"Grat","commands":{{"low":{{"label":"Tiefe Fläche"}}}}}}}}}}"#
    );
    let module = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    let low = vectorcraft_engine::cmd::plugin::command_id(id, "low");
    let shown = |app: &VectorcraftApp, lang: &str| {
        crate::i18n::set_current(crate::i18n::Lang::from_code(lang).unwrap());
        let item = menus::menu_entries(app).into_iter().find(|e| e.command.as_deref() == Some(low.as_str())).map(|e| (e.path, e.label));
        let row = crate::shortcut_editor::entry(&low).map(|e| (e.group, e.label));
        crate::i18n::set_current(crate::i18n::Lang::EN);
        (item, row)
    };
    let (de, en) = (shown(&app, "de"), shown(&app, "en"));
    app.run("plugin.remove", json!({"id": id})).unwrap();
    // Other tests count the items of Select and View: this one places its command in a menu no other test uses.
    let menu = || vec!["Object".to_string(), "Clipping Mask".to_string()];
    assert_eq!(de.0, Some((menu(), "Tiefe Fläche (Grat)".to_string())));
    assert_eq!(de.1, Some(("Object › Clipping Mask".to_string(), "Tiefe Fläche (Grat)".to_string())));
    assert_eq!(en.0, Some((menu(), "Low Area (Ridge)".to_string())));
    assert_eq!(en.1, Some(("Object › Clipping Mask".to_string(), "Low Area (Ridge)".to_string())));
}

/// Last Effect shows a live-effect plug-in's translated name as the plug-in gives it, even where it
/// matches text the app translates: "Open" in German stays "Open".
#[test]
fn last_effect_leaves_a_plugins_translated_name_as_it_gives_it() {
    let mut app = app();
    let effect = "test.ui.translated.last_effect";
    let manifest = format!(r#"{{"id":"{effect}","name":"Unseal","kind":"effect","translations":{{"de":{{"name":"Open"}}}}}}"#);
    let module = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    app.last_effect = Some((vectorcraft_plugins::effect::effect_id(effect), json!({})));
    let de = crate::i18n::Lang::from_code("de").unwrap();
    crate::i18n::set_current(de);
    let shown = menus::display_label(&app, "effect.last", "Last Effect…");
    crate::i18n::set_current(crate::i18n::Lang::EN);
    app.last_effect = None;
    app.run("plugin.remove", json!({"id": effect})).unwrap();
    assert_ne!(crate::i18n::tr(de, "Open"), "Open", "German translates the app's Open");
    assert_eq!(shown, crate::i18n::fmt(crate::i18n::tr(de, "Last Effect: {name}"), &[("name", "Open")]));
}

/// A filter's and an importer's menu item show their names as prompts do, a right-to-left override
/// escaped, as a filter with commands already showed its submenu.
#[test]
fn plugin_menu_items_escape_bidirectional_characters() {
    let mut app = app();
    let (filter, importer) = ("test.ui.bidi.filter", "test.ui.bidi.importer");
    // The override as a JSON escape in the manifest.
    let rlo = format!("\\u{:04X}", 0x202E);
    for manifest in [
        format!(r#"{{"id":"{filter}","name":"Flip{rlo}txt.exe","kind":"filter"}}"#),
        format!(r#"{{"id":"{importer}","name":"Read{rlo}fdp.exe","kind":"importer","extensions":["rdx"]}}"#),
    ] {
        let module = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module)})).unwrap();
    }
    let labels = [menu_labels(&dialogs::plugin::object_menu()), menu_labels(&dialogs::plugin::open_with_menu())].concat();
    assert!(labels.contains(&"Flip\\u{202E}txt.exe".to_string()), "{labels:?}");
    assert!(labels.contains(&"Read\\u{202E}fdp.exe…".to_string()), "{labels:?}");
    assert!(!labels.iter().any(|l| l.contains('\u{202E}')), "{labels:?}");
    for id in [filter, importer] {
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}
