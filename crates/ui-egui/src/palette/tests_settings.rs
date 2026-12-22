use std::sync::Arc;

use craft::keymap::CommandRef;
use craft::ui::runtime::commands::FireSource;
use serde_json::json;
use vectorcraft_engine::Session;

use super::super::tests::{Window, app_on, built_for, entry, fire, id_of, ranked};
use super::super::{Built, command_matches, kept_build};
use super::*;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::Panel;

/// An app that lists the settings inside windows, with a selected rectangle.
fn listing() -> VectorcraftApp {
    let mut app = app_on(Session::new());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    app
}

/// Whether `id` names a setting inside a window.
fn is_setting(id: &str) -> bool {
    id.contains('#')
}

/// The label of the result `id`.
fn label(built: &Built, id: &str) -> String {
    entry(&built.entries, id).label().as_str().to_string()
}

/// Picks the result `id` of `built`: runs the entry's own command as the palette does.
fn pick(app: &mut VectorcraftApp, built: &Built, id: &str) {
    let command = entry(&built.entries, id).command().clone();
    let ctx = app.ui_ctx.clone().unwrap();
    fire(app, &ctx, command, FireSource::Palette);
}

#[test]
fn settings_are_no_results_until_the_preference_is_on() {
    let built = built_for(&app_on(Session::new()));
    assert!(!built.entries.iter().any(|e| is_setting(id_of(e))), "no setting is listed");
    assert!(!built.entries.iter().any(|e| id_of(e) == "preferences:General"), "General is no result");
    assert!(built.entries.iter().any(|e| id_of(e) == "preferences:Units"), "the drawing pages stay listed");
}

#[test]
fn a_panel_setting_is_found_by_its_label_and_opens_its_panel() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "panel:magicWand#Tolerance";
    assert_eq!(label(&built, id), "Tolerance, in Magic Wand");
    assert!(ranked(&built, "tolerance magic").iter().any(|found| found == id));
    assert_eq!(label(&built, "panel:stroke#Miter limit"), "Miter limit, in Stroke", "a label a shared editor draws");
    assert!(!crate::panel_docking::showing(&app.ui, "magicWand"));
    pick(&mut app, &built, id);
    assert!(crate::panel_docking::showing(&app.ui, "magicWand"), "{}", app.ui.status);
}

#[test]
fn picking_weight_keeps_stroke_showing_and_brings_it_forward() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "panel:stroke#Weight";
    let showing = |app: &VectorcraftApp| crate::panel_docking::showing(&app.ui, "stroke");
    app.run("window.panel.float", json!({"panel": "stroke"})).unwrap();
    assert!(showing(&app));
    pick(&mut app, &built, id);
    assert!(showing(&app));

    app.run("window.panel.float", json!({"panel": "gradient", "onto": "stroke"})).unwrap();
    app.run("window.panel.activate", json!({"panel": "gradient"})).unwrap();
    assert!(!showing(&app));
    pick(&mut app, &built, id);
    assert!(showing(&app));
}

#[test]
fn picking_weight_lists_stroke_in_recents() {
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let built = built_for(&window.app);
    let query = "Weight, in Stroke";
    assert_eq!(ranked(&built, query).first().map(String::as_str), Some("panel:stroke#Weight"));
    window.pick_typed(query, 0);

    let panel = entry(&built.entries, "panel:stroke");
    assert_eq!(window.app.ui.recent_commands, std::slice::from_ref(panel.command()));
    window.app.ui.palette_open = true;
    window.frame(vec![]);
    let nodes = window.frame(vec![]);
    let rows: Vec<_> = nodes.iter().filter(|node| node.role() == egui::accesskit::Role::ListBoxOption).collect();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].label().is_some_and(|label| label.starts_with(panel.label().as_str())));
}

#[test]
fn a_dialog_setting_opens_its_dialog() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "object.move#Transform Patterns";
    assert_eq!(label(&built, id), "Transform Patterns, in Move");
    assert!(ranked(&built, "transform patterns").iter().any(|found| found == id));
    pick(&mut app, &built, id);
    let open = app.dialogs().unwrap().with(|host| host.open_dialogs());
    assert!(open.iter().any(|dialog| dialog.key.as_deref() == Some("object.move")), "{}", app.ui.status);
}

/// A dialog whose menu item says only "Options…" is named by its heading, and the generic parameter dialog's settings
/// are the parameters its menu item gives.
#[test]
fn a_dialogs_settings_name_the_dialog_they_are_in() {
    let built = built_for(&listing());
    assert_eq!(label(&built, "object.repeat.options#Grid Type"), "Grid Type, in Repeat Options");
    assert_eq!(label(&built, "text.areaOptions#Text Flow"), "Text Flow, in Area Type Options");
    assert_eq!(label(&built, "object.path.cleanUp#Stray Points"), "Stray Points, in Clean Up");
}

#[test]
fn an_effects_settings_are_the_rows_of_its_dialog() {
    let built = built_for(&listing());
    let of = |effect: &str| -> Vec<&str> {
        let start = format!("effect:{effect}#");
        built.entries.iter().filter(|e| id_of(e).starts_with(&start)).map(|e| e.label().as_str()).collect()
    };
    let shadow = of("stylize.dropShadow");
    assert!(shadow.contains(&"Darkness, in Drop Shadow"), "{shadow:?}");
    assert!(shadow.iter().all(|label| label.ends_with(", in Drop Shadow")), "{shadow:?}");
}

#[test]
fn a_rasterize_effect_setting_opens_its_dialog_with_the_row() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "effect:rasterize#Background";
    assert_eq!(label(&built, id), "Background, in Effect › Rasterize");
    pick(&mut app, &built, id);
    let dialog = crate::tests::picks::open_dialogs(&app).pop().expect("Rasterize effect dialog opened");
    assert_eq!(dialog.key.as_deref(), Some("effect"));
    assert!(dialog.fields.unwrap().get("background").is_some());
}

#[test]
fn an_object_rasterize_setting_opens_its_dialog_with_the_row() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "object.rasterize#Background";
    assert_eq!(label(&built, id), "Background, in Object › Rasterize");
    pick(&mut app, &built, id);
    let dialog = crate::tests::picks::open_dialogs(&app).pop().expect("Object Rasterize dialog opened");
    assert_eq!(dialog.key.as_deref(), Some("object.rasterize"));
    assert!(dialog.fields.unwrap().get("background").is_some());
}

#[test]
fn a_preferences_setting_opens_its_page() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "preferences:General#Keyboard Increment";
    assert_eq!(label(&built, id), "Keyboard Increment, in Preferences › General");
    assert!(ranked(&built, "keyboard increment").iter().any(|found| found == id));
    pick(&mut app, &built, id);
    let fields = crate::prefs_dialog::fields(&app).expect("Preferences opened");
    assert_eq!(fields["__category"], json!("General"));
}

/// The scratch disks and the older clipboard format are stored but not shown, and a test session has no program to edit
/// placed files with, so Edit Original with has no row either.
#[test]
fn rows_that_preferences_does_not_show_are_not_listed() {
    let app = listing();
    let names: Vec<String> = crate::prefs_dialog::setting_names(&app, Lang::EN).map(|(_, english, _)| english).collect();
    let listed = |name: &str| names.iter().any(|n| n == name);
    assert!(listed("Show Tool Tips") && listed("Export Preferences…"), "{names:?}");
    for hidden in ["Legacy Vector Clipboard (No Transparency)", "Edit Original with:"] {
        assert!(!listed(hidden), "{hidden}");
    }
}

/// AI Integrations shows its own switches, or with the launcher's switch the folders and the choice for a closed app.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_agent_settings_listed_are_the_ones_the_page_shows() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    let of = |launcher: bool| {
        let switch = AgentSwitch::fixed(launcher, false);
        let agents = crate::agents::Agents::new(None, "VectorCraft test".into(), switch, AgentSettings::default(), Box::new(|_, _| Ok(())));
        let app = listing().with_agents(agents);
        let built = built_for(&app);
        let page = |setting: &str| built.by_id.contains_key(&format!("preferences:AI Integrations#{setting}"));
        ["Control Port", "Allow Agent Control", "Folder agents can save to"].map(page)
    };
    assert_eq!(of(false), [true, true, false]);
    assert_eq!(of(true), [true, false, true]);
}

/// The kept entries follow the preference both ways, without a change to anything else they are built from.
#[test]
fn turning_the_preference_on_or_off_rebuilds_the_entries() {
    let mut app = app_on(Session::new());
    let ctx = crate::testing::ui_context();
    let lists = |app: &mut VectorcraftApp, on: bool| {
        app.run("prefs.set", json!({"key": "searchFindsSettings", "value": on})).unwrap();
        let mut built: Option<Arc<Built>> = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| built = Some(kept_build(app, ui)));
        out.textures_delta.clear();
        built.expect("the pass ran").by_id.contains_key("panel:magicWand#Tolerance")
    };
    assert_eq!([false, true, false].map(|on| lists(&mut app, on)), [false, true, false]);
}

/// The kept Paragraph results follow the East Asian options preference.
#[test]
fn east_asian_options_rebuild_the_kept_paragraph_entries() {
    let mut app = listing();
    let ctx = crate::testing::ui_context();
    let mut shown = |on| {
        app.session.prefs.show_east_asian_options = on;
        let mut built = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| built = Some(kept_build(&mut app, ui)));
        out.textures_delta.clear();
        let built = built.expect("the pass ran");
        let id = "panel:paragraph#Mojikumi Set";
        built.by_id.contains_key(id).then(|| label(&built, id))
    };
    assert_eq!(shown(false), None);
    assert_eq!(shown(true).as_deref(), Some("Mojikumi Set, in Paragraph"));
    assert_eq!(shown(false), None);
}

/// Brightness/Contrast is searchable by the Brightness slider's label.
#[test]
fn brightness_contrast_lists_its_brightness_slider() {
    let built = built_for(&listing());
    assert_eq!(label(&built, "effect:adjust.brightnessContrast#Brightness"), "Brightness, in Brightness/Contrast");
}

/// A 3D effect lists the settings of each page of its dialog and those of a light, but no heading and no setting the
/// dialog lacks: the lights of the classic effects have no color.
#[test]
fn a_3d_effect_lists_the_settings_of_every_page() {
    let built = built_for(&listing());
    let has = |id: &str| built.entries.iter().any(|e| id_of(e) == id);
    for setting in ["Bevel Shape", "Perspective", "Ambient Light", "Shadows", "Intensity", "Color"] {
        assert!(has(&format!("effect:threeD.extrude#{setting}")), "{setting}");
    }
    assert!(!has("effect:threeD.extrude#Bevel"), "a heading is no setting");
    assert!(!has("effect:threeD.extrude#Shadow Bounds"), "shown only while Shadows is on");
    assert!(has("effect:threeD.classicExtrude#Highlight Size"));
    assert!(has("effect:threeD.classicExtrude#Light behind the object"));
    assert!(!has("effect:threeD.classicExtrude#Color"));
}

/// Recent Commands and a toolbar's command buttons show the first result of a command, which stays the window's own.
#[test]
fn a_window_stays_the_first_result_of_its_command_and_toolbars_get_no_settings() {
    let mut app = listing();
    let built = built_for(&app);
    let panel = CommandRef::with_params("window.panel", json!({"panel": "magicWand"}));
    assert_eq!(built.entries.iter().find(|e| *e.command() == panel).map(id_of), Some("panel:magicWand"));

    let ctx = crate::testing::ui_context();
    let mut found = Vec::new();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| found = command_matches(&mut app, ui, "transform patterns", 40));
    out.textures_delta.clear();
    assert!(!found.iter().any(|(id, _)| is_setting(id)), "{found:?}");
}

#[test]
fn a_setting_is_named_in_the_interface_language_and_found_in_english() {
    let app = listing();
    let entries = super::super::entries(&app, Lang::from_code("fr").unwrap());
    let tolerance = entry(&entries, "panel:magicWand#Tolerance");
    let label = tolerance.label().as_str();
    assert!(label.starts_with("Tolérance") && label.ends_with("Baguette magique"), "{label}");
    assert_eq!(tolerance.english().map(|l| l.as_str()), Some("Tolerance, in Magic Wand"));
    let spacing = entry(&entries, "panel:paragraph#Add space before paragraph");
    assert!(spacing.label().as_str().starts_with("Espace avant le paragraphe"), "{}", spacing.label().as_str());
    let cap = entry(&entries, "effect:threeD.extrude#Cap");
    assert!(cap.label().as_str().starts_with("Fermeture"), "a solid's cap, not a stroke's: {}", cap.label().as_str());
    let ridges = entry(&entries, "effect:distort.zigZag#Ridges per segment");
    assert!(ridges.label().as_str().starts_with("Crêtes par segment"), "{}", ridges.label().as_str());
    assert_eq!(ridges.english().map(|l| l.as_str()), Some("Ridges per segment, in Zig Zag"), "an effect's own label, not its parameter");
}

#[test]
fn the_magic_wand_labels_are_the_ones_the_panel_draws() {
    let panel = Panel::new(listing(), crate::panels::magic_wand::show);
    let read = panel.read_out().join("\n");
    let (_, labels) = PANELS.iter().find(|(panel, _)| *panel == "magicWand").unwrap();
    for label in *labels {
        assert!(read.contains(plain(label)), "{label} is not in the panel:\n{read}");
    }
}

/// The tables name windows and labels by text, so a renamed command, panel, parameter or label would drop its results
/// or show a label no window has.
#[test]
fn the_tables_name_only_windows_and_labels_that_exist() {
    let app = app_on(Session::new());
    let entries = super::super::entries(&app, Lang::EN);
    let written = crate::i18n::tests::tl_literals();
    let panels = PANELS.iter().map(|(panel, labels)| (format!("panel:{panel}"), *labels));
    let dialogs = DIALOGS.iter().map(|dialog| (dialog.command.to_string(), dialog.labels));
    let shared = SHARED.iter().map(|(panel, _)| (format!("panel:{panel}"), &[][..]));
    let parameters = PARAMETERS.iter().map(|(command, ..)| (command.to_string(), &[][..]));
    let mut stale = Vec::new();
    for (target, labels) in panels.chain(dialogs).chain(shared).chain(parameters) {
        if !entries.iter().any(|e| id_of(e) == target) {
            stale.push(target.clone());
        }
        stale.extend(labels.iter().filter(|label| !written.contains(**label)).map(|label| format!("{target}: {label}")));
    }
    for (command, _, keys) in PARAMETERS {
        stale.extend(keys.iter().filter(|key| !crate::dialogs::command::takes(command, key)).map(|key| format!("{command}: {key}")));
    }
    assert!(stale.is_empty(), "{stale:?}");
}
