use std::sync::Arc;

use craft::keymap::CommandRef;
use craft::ui::patterns::panels::CommandPalette;
use craft::ui::runtime::commands::FireSource;
use serde_json::json;
use vectorcraft_engine::Session;

use super::super::tests::{Window, app_on, built_for, entry, fire, id_of, ranked};
use super::super::{Built, command_matches, kept_build};
use super::*;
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
fn only_start_arrow_is_a_result_until_settings_are_listed() {
    let built = built_for(&app_on(Session::new()));
    let settings: Vec<&str> = built.entries.iter().map(id_of).filter(|id| is_setting(id)).collect();
    assert_eq!(settings, ["tool:width#Start Arrow"], "only the preference with no row in the Preferences window is listed");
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
    assert_eq!(label(&built, "panel:transform#X position"), "X position, in Transform");
    assert_eq!(label(&built, "edit.colorSettings#RGB Policy"), "RGB Policy, in Color Settings", "its command scrolls to the section");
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

/// The Repeater panel's Resize Changes Copy Count is found by its label and by the name of the preference that new
/// Repeaters start with. Both results open the panel and not Preferences.
#[test]
fn the_repeaters_resize_option_opens_its_panel_by_either_name() {
    for name in ["Resize Changes Copy Count", "Resize Repeater Grids by Changing the Copy Count"] {
        let mut app = listing();
        let built = built_for(&app);
        let id = format!("panel:repeater#{name}");
        assert!(ranked(&built, name).contains(&id), "{name}");
        let in_preferences = built.entries.iter().map(id_of).find(|id| id.starts_with("preferences:") && id.ends_with(name));
        assert_eq!(in_preferences, None);
        assert!(!crate::panel_docking::showing(&app.ui, "repeater"));
        pick(&mut app, &built, &id);
        assert!(crate::panel_docking::showing(&app.ui, "repeater"), "{name}: {}", app.ui.status);
        assert!(!crate::prefs_dialog::is_open(&app));
    }
}

/// The Repeater panel's flip buttons and the settings it shares with Repeat Options are found by the panel's labels.
#[test]
fn the_repeaters_settings_are_found_by_the_panels_labels() {
    let built = built_for(&listing());
    for name in ["Flip", "Rotation", "Minimum Scale", "Maximum Scale", "Tone Rotation"] {
        let id = format!("panel:repeater#{name}");
        assert_eq!(label(&built, &id), format!("{name}, in Repeater"));
        assert!(ranked(&built, &format!("{name} repeater")).contains(&id), "{name}");
    }
}

/// A preference whose control is on a panel or in a dialog is found by its own name, which opens that panel or dialog
/// and not Preferences.
#[test]
fn a_preference_with_its_control_elsewhere_opens_that_panel_or_dialog() {
    let mut app = listing();
    let built = built_for(&app);
    for (name, target) in [
        ("Expand as Wireframes Traces Strokes as Single Lines", "panel:threeD"),
        ("Open Swatch Color Groups as Folders", "panel:swatches"),
        ("Export for Screens: Show Extended Options", "file.exportForScreens"),
    ] {
        let id = format!("{target}#{name}");
        assert!(ranked(&built, name).contains(&id), "{name}");
        let in_preferences = built.entries.iter().map(id_of).find(|id| id.starts_with("preferences:") && id.ends_with(name));
        assert_eq!(in_preferences, None);
        pick(&mut app, &built, &id);
        match target.strip_prefix("panel:") {
            Some(panel) => assert!(crate::panel_docking::showing(&app.ui, panel), "{name}: {}", app.ui.status),
            None => assert!(app.any_dialog_open(), "{name}: {}", app.ui.status),
        }
    }
    assert!(!crate::prefs_dialog::is_open(&app));
}

/// Trace Strokes as Single Lines does not show on every page of the 3D and Materials panel: a pick of it, by the name on
/// the box or the preference's own, opens a page that does. The panel's own result keeps the page, and a pick refused
/// in Presentation Mode does too.
#[test]
fn a_setting_on_some_pages_of_a_panel_opens_one_of_them() {
    let mut app = listing();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {}})).unwrap();
    let built = built_for(&app);
    let ids = ["Trace Strokes as Single Lines", "Expand as Wireframes Traces Strokes as Single Lines"].map(|name| format!("panel:threeD#{name}"));
    for id in &ids {
        app.three_d.page = "lighting".into();
        pick(&mut app, &built, "panel:threeD");
        assert_eq!(app.three_d.page, "lighting", "{id}");
        pick(&mut app, &built, id);
        assert!(crate::panel_docking::showing(&app.ui, "threeD"), "{id}: {}", app.ui.status);
        assert_eq!(app.three_d.page, "object", "{id}");
    }
    app.three_d.page = "lighting".into();
    app.ui.screen_mode = 3;
    pick(&mut app, &built, &ids[0]);
    assert!(app.ui.status.contains("Presentation Mode"), "{}", app.ui.status);
    assert_eq!(app.three_d.page, "lighting");
    app.ui.screen_mode = 0;
    pick(&mut app, &built, &ids[0]);
    assert!(Panel::new(app, crate::panels::three_d::show).shows("Trace Strokes as Single Lines"));
}

/// A setting that opens a page of its panel is recorded as a pick of the panel, as the panel's other settings are.
#[test]
fn a_setting_on_one_page_is_a_recent_pick_of_its_panel() {
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let query = "Trace Strokes as Single Lines, in 3D and Materials";
    let built = built_for(&window.app);
    assert_eq!(ranked(&built, query).first().map(String::as_str), Some("panel:threeD#Trace Strokes as Single Lines"));
    window.pick_typed(query, 0);
    let panel = entry(&built.entries, "panel:threeD").command();
    assert_eq!(window.app.ui.recent_commands, std::slice::from_ref(panel));
    assert_eq!(window.app.ui.command_uses.count_of(&panel.key_text()), 1);
    assert_eq!(window.app.three_d.page, "object");

    // In a full list that holds the panel, the pick moves the panel to the front and drops nothing.
    let recent = &mut window.app.ui.recent_commands;
    for at in 0..100 {
        CommandPalette::remember(recent, CommandRef::new(format!("test.earlier{at}")));
    }
    CommandPalette::remember(recent, panel.clone());
    let moved = recent.clone();
    recent.swap(0, 1);
    window.pick_typed(query, 0);
    assert_eq!(window.app.ui.recent_commands, moved);
}

/// The name of a setting in a tool's options finds the tool while settings have no results of their own.
#[test]
fn a_tools_option_finds_the_tool_with_settings_unlisted() {
    let mut app = listing();
    app.run("prefs.set", json!({"key": "searchFindsSettings", "value": false})).unwrap();
    let found = ranked(&built_for(&app), "curve normal divisions");
    assert_eq!(found.first().map(String::as_str), Some("tool:measureInspect"), "{found:?}");
}

/// A setting of a tool's options opens them; the tool's own result chooses the tool. Both show the tool's toolbar,
/// which follows a change of the toolbars.
#[test]
fn a_tools_option_opens_the_tools_options() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "tool:measureInspect#Curve Normal Divisions";
    assert_eq!(label(&built, id), "Curve Normal Divisions, in Measure & Inspect Tool Options");
    assert!(ranked(&built, "curve normal divisions").iter().any(|found| found == id));
    pick(&mut app, &built, id);
    let dialog = crate::tests::picks::open_dialogs(&app).pop().expect("the tool's options opened");
    assert_eq!(dialog.fields.unwrap()["measureCurveNormalDivisions"], json!(20));
    assert_ne!(app.session.tool_id(), "measureInspect", "the tool in use stays");

    let ctx = crate::testing::ui_context();
    let homes = |app: &mut VectorcraftApp| {
        let mut built = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| built = Some(kept_build(app, ui)));
        out.textures_delta.clear();
        let built = built.expect("the pass ran");
        ["tool:measureInspect", id].map(|id| entry(&built.entries, id).home().map(|home| home.as_str().to_string()))
    };
    let before = homes(&mut app);
    assert_eq!(before[0], before[1]);
    crate::toolbar::set_shown(&mut app, false);
    crate::custom_toolbars::create(&mut app, "Checks").unwrap();
    crate::custom_toolbars::find_mut(&mut app.ui, "Checks").unwrap().slots = vec![vec!["measureInspect".into()]];
    let after = homes(&mut app);
    assert_eq!(after, [Some("Checks".to_string()), Some("Checks".to_string())]);
}

/// The Width tool's setting is a switch in the Control bar: its result selects the tool and shows the bar and its Tool
/// Options group, whether the other settings are listed or not.
#[test]
fn the_width_tools_setting_leads_to_the_control_bar() {
    let id = "tool:width#Start Arrow";
    for listed in [false, true] {
        let mut app = listing();
        app.run("prefs.set", json!({"key": "searchFindsSettings", "value": listed})).unwrap();
        app.ui.control_bar = false;
        app.ui.control_bar_hidden_groups = ["toolOptions".to_string()].into();
        let built = built_for(&app);
        assert_eq!(label(&built, id), "Start Arrow, in Width Tool Options");
        assert!(ranked(&built, "start arrow").iter().any(|found| found == id), "listed: {listed}");
        let found = ranked(&built, "show a start arrow with the width tool");
        assert!(found.iter().any(|found| found == id), "the preference's own name finds it, listed: {listed}: {found:?}");
        assert!(ranked(&built, "showing start arrow").iter().any(|found| found == id), "another form of its word, listed: {listed}");
        pick(&mut app, &built, id);
        assert_eq!(app.session.tool_id(), "width", "{}", app.ui.status);
        assert!(app.ui.control_bar, "listed: {listed}");
        assert!(!app.ui.control_bar_hidden_groups.contains("toolOptions"), "listed: {listed}");
    }
}

/// Where the Control bar can't show the Width tool's switch, a pick of its result says why, keeps the tool in use and is
/// not counted.
#[test]
fn the_width_tools_setting_is_refused_where_the_bar_cannot_show_it() {
    let mut presenting = listing();
    presenting.ui.screen_mode = 3;
    for (mut app, why) in [(app_on(Session::new()), "no document"), (presenting, "Presentation Mode")] {
        let tool = app.session.tool_id().to_string();
        let built = built_for(&app);
        pick(&mut app, &built, "tool:width#Start Arrow");
        assert!(app.ui.status.contains(why), "{}", app.ui.status);
        assert_eq!(app.session.tool_id(), tool);
        assert!(app.ui.command_uses.is_empty(), "{why}: a refused pick is not counted");
    }
}

/// The settings in the Arc's, the Ellipse's and the Paintbrush's options open them.
#[test]
fn settings_in_the_drawing_tools_dialogs_lead_to_them() {
    for (id, name, field) in [
        ("tool:arc#Ease Arc Ends Toward the Chord", "Ease Arc Ends Toward the Chord, in Arc Segment Tool Options", "easeEnds"),
        ("tool:ellipse#Keep Ellipses with Other Anchor Counts Live", "Keep Ellipses with Other Anchor Counts Live, in Ellipse Tool Options", "live"),
        ("tool:paintbrush#Paintbrush Click Draws a Dot", "Paintbrush Click Draws a Dot, in Paintbrush Tool Options", "clickDrawsDot"),
    ] {
        let mut app = listing();
        let built = built_for(&app);
        assert_eq!(label(&built, id), name);
        pick(&mut app, &built, id);
        let dialog = crate::tests::picks::open_dialogs(&app).pop().expect("the tool's options opened");
        assert_eq!(dialog.fields.unwrap()[field], json!(false));
    }
}

/// A dialog whose menu item says only "Options…" is named by its heading, and the generic parameter dialog's settings
/// are the parameters its menu item gives.
#[test]
fn a_dialogs_settings_name_the_dialog_they_are_in() {
    let built = built_for(&listing());
    assert_eq!(label(&built, "object.repeat.options#Grid Type"), "Grid Type, in Repeat Options");
    assert_eq!(label(&built, "text.areaOptions#Text Flow"), "Text Flow, in Area Type Options");
    assert_eq!(label(&built, "object.path.cleanUp#Stray Points"), "Stray Points, in Clean Up");
    assert_eq!(label(&built, "file.export.pdf#Downsampling"), "Downsampling, in Save as PDF");
    assert_eq!(label(&built, "file.export.svg#Minify"), "Minify, in SVG Options");
    assert_eq!(label(&built, "ui.packageDialog#Copy Links"), "Copy Links, in Package");
    assert_eq!(label(&built, "ui.newArtboard#Show Center Mark"), "Show Center Mark, in New Artboard Options", "not the active artboard's");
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
    let elsewhere: Vec<_> = shadow.iter().filter(|label| !label.ends_with(", in Drop Shadow")).collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");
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

/// A check box that another setting can dim, and the one that changes the whole layout, open their page and keep their
/// values.
#[test]
fn a_check_box_that_needs_its_page_opens_it() {
    for key in ["showToolCards", "animatedZoom", "touchWorkspace"] {
        let mut app = listing();
        let built = built_for(&app);
        let page = vectorcraft_ui_dialogs::prefs_dialog::placement::place(key).expect("a row of Preferences").0.id;
        let id = format!("preferences:{page}#{}", spec(key).expect("a preference").label);
        assert_eq!(entry(&built.entries, &id).command(), &CommandRef::with_params("edit.preferences", json!({ "setting": key })));
        let before = app.session.prefs.to_json();
        pick(&mut app, &built, &id);
        assert_eq!(crate::prefs_dialog::page(&app), Some(page), "{key}: {}", app.ui.status);
        assert_eq!(app.session.prefs.to_json(), before, "{key}");
    }
}

/// The buttons that share the row Preferences File open its page, so that no pick gives another button the focus.
#[test]
fn a_button_that_shares_its_row_opens_the_page() {
    let built = built_for(&listing());
    let page = entry(&built.entries, "preferences:General").command();
    for name in ["Export Preferences", "Reset All Preferences"] {
        assert_eq!(entry(&built.entries, &format!("preferences:General#{name}")).command(), page, "{name}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_language_packs_setting_uses_its_page_command() {
    if !crate::testing::in_own_process("palette::settings::tests::a_language_packs_setting_uses_its_page_command") {
        return;
    }
    vectorcraft_engine::packs::use_font_store();
    let built = built_for(&listing());
    let page = entry(&built.entries, "preferences:Language Packs");
    let setting = entry(&built.entries, "preferences:Language Packs#Refresh List");
    assert_eq!(setting.command(), page.command());
}

/// A setting that opens its Preferences page is recorded as a pick of the page.
#[test]
fn a_preferences_setting_is_a_recent_pick_of_its_page() {
    let mut window = Window::new();
    window.app.run("prefs.set", json!({"key": "searchFindsSettings", "value": true})).unwrap();
    let query = "Keyboard Increment, in Preferences › General";
    let built = built_for(&window.app);
    assert_eq!(ranked(&built, query).first().map(String::as_str), Some("preferences:General#Keyboard Increment"));
    window.pick_typed(query, 0);
    let page = entry(&built.entries, "preferences:General").command();
    assert_eq!(window.app.ui.recent_commands, std::slice::from_ref(page));
    assert_eq!(window.app.ui.command_uses.count_of(&page.key_text()), 1);
    assert_eq!(crate::prefs_dialog::page(&window.app), Some("General"));
}

/// The old names of the two boxes find the one Title Bar setting, on the systems that show it.
#[cfg(not(any(target_arch = "wasm32", target_os = "macos", target_os = "windows")))]
#[test]
fn title_bar_search_aliases_open_the_combined_setting_page() {
    let mut app = listing();
    let built = built_for(&app);
    let id = "preferences:User Interface#Title Bar";
    let de = Lang::from_code("de").unwrap();
    let localized = super::super::entries(&app, de);
    for old_key in ["systemTitleBar", "appTitleBar"] {
        let old_name = vectorcraft_engine::cmd::prefscmds::spec(old_key).unwrap().label;
        assert!(!built.by_id.contains_key(&format!("preferences:User Interface#{old_name}")));
        assert!(entry(&localized, id).ids().iter().any(|alias| alias == tr(de, old_name)));
        let results = ranked(&built, old_name);
        let found = results.iter().find(|found| found.as_str() == id).expect("the old name finds Title Bar");
        pick(&mut app, &built, found);
        assert_eq!(crate::prefs_dialog::page(&app), Some("User Interface"));
        crate::prefs_dialog::cancel(&mut app);
    }
}

/// The scratch disks and the older clipboard format are stored but not shown, and a test session has no program to edit
/// placed files with, so Edit Original with has no row either.
#[test]
fn rows_that_preferences_does_not_show_are_not_listed() {
    let app = listing();
    let names: Vec<String> = crate::prefs_dialog::setting_names(&app, Lang::EN).map(|setting| setting.english).collect();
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
        let command = entry(&built.entries, "preferences:AI Integrations").command();
        assert_eq!(entry(&built.entries, "preferences:AI Integrations#Control Port").command(), command);
        let page = |setting: &str| built.by_id.contains_key(&format!("preferences:AI Integrations#{setting}"));
        ["Control Port", "Allow Agent Control", "Folder agents can save to", "Let agents use files outside their folders"].map(page)
    };
    assert_eq!(of(false), [true, true, false, true]);
    assert_eq!(of(true), [true, false, true, true]);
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
        assert_eq!(built.by_id.contains_key("panel:character#Tsume"), on, "a row the shared editor draws");
        built.by_id.contains_key(id).then(|| label(&built, id))
    };
    assert_eq!(shown(false), None);
    assert_eq!(shown(true).as_deref(), Some("Mojikumi Set, in Paragraph"));
    assert_eq!(shown(false), None);
}

/// The kept results follow the Middle Eastern and Indic options and the extended Export for Screens dialog.
#[test]
fn indic_and_extended_export_options_rebuild_the_kept_entries() {
    let mut app = listing();
    let ctx = crate::testing::ui_context();
    let mut listed = |on| {
        app.session.prefs.show_indic_options = on;
        app.session.prefs.export_for_screens_extended = on;
        let mut built = None;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| built = Some(kept_build(&mut app, ui)));
        out.textures_delta.clear();
        let built = built.expect("the pass ran");
        let ids = [
            "panel:paragraph#Insert Kashidas",
            "panel:character#Vertical Diacritic Position",
            "file.exportForScreens#Export Preset",
            "file.exportForScreens#Create Sub-folders",
        ];
        ids.map(|id| built.by_id.contains_key(id))
    };
    assert_eq!(listed(false), [false, false, false, true]);
    assert_eq!(listed(true), [true, true, true, false]);
}

/// A host that saves by downloading has no folder to pick in Package or Export for Screens.
#[test]
fn a_host_that_downloads_lists_no_folder_rows() {
    let mut app = listing();
    let folders = |app: &VectorcraftApp| {
        let built = built_for(app);
        ["ui.packageDialog#Location", "file.exportForScreens#Export to", "ui.packageDialog#Folder Name"].map(|id| built.by_id.contains_key(id))
    };
    assert_eq!(folders(&app), [true, true, true]);
    app.services.download = Some(Box::new(|_, _| Ok(())));
    assert_eq!(folders(&app), [false, false, true]);
}

/// The shared Find dialog's own checkboxes are listed with the ones the app adds to it.
#[test]
fn find_and_replace_lists_the_checkboxes_of_the_shared_dialog() {
    let built = built_for(&listing());
    for setting in ["Match case", "Find whole words only", "Check Hidden Layers"] {
        assert_eq!(label(&built, &format!("edit.findReplace#{setting}")), format!("{setting}, in Find and Replace"));
    }
}

/// A row that holds several settings has a result for each, and the row's own name is no setting.
#[test]
fn a_row_of_several_settings_lists_each() {
    let built = built_for(&listing());
    for setting in ["Scale Vertical", "Move Horizontal", "Rotate Angle"] {
        assert_eq!(label(&built, &format!("effect:distort.transform#{setting}")), format!("{setting}, in Transform"));
        assert_eq!(label(&built, &format!("object.transformEach#{setting}")), format!("{setting}, in Transform Each"));
    }
    assert!(!built.by_id.contains_key("effect:distort.transform#Transform"));
    assert_eq!(label(&built, "effect:addon.color.duotone#Tone 2"), "Tone 2, in Duotone");
    assert_eq!(label(&built, "effect:addon.color.duotone#Points"), "Points, in Duotone");
    assert_eq!(label(&built, "effect:adjust.curves#Points"), "Points, in Curves");
    for setting in ["Blur Center", "Horizontal", "Vertical"] {
        assert_eq!(label(&built, &format!("effect:blur.radial#{setting}")), format!("{setting}, in Radial Blur"));
    }
}

/// Halftone's ink angles show only with CMYK screens and its first settings are Mono; they are found all the same.
#[test]
fn a_row_shown_only_for_some_values_is_listed() {
    let built = built_for(&listing());
    let id = format!("effect:{}#Cyan Angle", vectorcraft_effects::addons::halftone::HALFTONE);
    assert!(built.by_id.contains_key(&id));
}

/// Guide Grid shows these rows only for some ways to make columns, rows and gutters.
#[test]
fn guide_grid_lists_the_rows_it_shows_only_for_some_choices() {
    let built = built_for(&listing());
    let rows = ["Columns", "Column Width", "Align Columns", "Rows", "Row Height", "Align Rows", "Units Across and Down", "Units per Gutter"];
    for row in rows {
        assert_eq!(label(&built, &format!("guide.grid#{row}")), format!("{row}, in Guide Grid"));
    }
}

/// Free Distort's one row has the dialog's own name, so the effect's result stands for it.
#[test]
fn a_row_named_as_its_window_has_no_result_of_its_own() {
    let built = built_for(&listing());
    assert!(built.by_id.contains_key("effect:distort.freeDistort"));
    assert!(!built.by_id.contains_key("effect:distort.freeDistort#Free Distort"));
}

/// Brightness/Contrast is searchable by the Brightness slider's label.
#[test]
fn brightness_contrast_lists_its_brightness_slider() {
    let built = built_for(&listing());
    assert_eq!(label(&built, "effect:adjust.brightnessContrast#Brightness"), "Brightness, in Brightness/Contrast");
}

/// A 3D effect lists the settings of each page of its dialog and those of a light, but no heading and no setting the
/// dialog lacks.
#[test]
fn a_3d_effect_lists_the_settings_of_every_page() {
    let built = built_for(&listing());
    let has = |id: &str| built.entries.iter().any(|e| id_of(e) == id);
    for setting in ["Bevel Shape", "Perspective", "Ambient Light", "Environment", "Shadows", "Intensity", "Color"] {
        assert!(has(&format!("effect:threeD.extrude#{setting}")), "{setting}");
    }
    assert!(!has("effect:threeD.extrude#Bevel"), "a heading is no setting");
    assert!(has("effect:threeD.extrude#Shadow Bounds"), "shown while Shadows is on, which is off at first");
    assert!(has("panel:threeD#Roughness") && has("panel:threeD#Metallic"), "the panel's Materials page");
    assert!(has("panel:threeD#Bevel Shape") && has("panel:threeD#Revolve angle"), "the panel shows each 3D effect's settings");
    assert!(has("effect:threeD.revolve#Show axis") && !has("panel:threeD#Show axis"), "only the dialog has the axis");
    assert!(!has("effect:threeD.extrude#Roughness"), "the dialog has no Materials page");
    assert!(has("effect:threeD.classicExtrude#Highlight Size"));
    assert!(has("effect:threeD.classicExtrude#Light behind the object"));
    assert!(has("effect:threeD.classicExtrude#Color"), "shown while Shading Color is Custom, which is Black at first");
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

/// Expert is a word of a setting (Expert Fractions) and one letter from Export: a toolbar's search finds the export
/// commands with it whether settings are listed or not.
#[test]
fn a_toolbars_search_finds_a_near_spelling_with_settings_listed() {
    let mut app = listing();
    let ctx = crate::testing::ui_context();
    let mut found = |on| {
        app.session.prefs.search_finds_settings = on;
        let mut found = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| found = command_matches(&mut app, ui, "expert", 40));
        out.textures_delta.clear();
        found
    };
    let without = found(false);
    assert!(without.iter().any(|(id, _)| id == "file.exportForScreens"), "{without:?}");
    assert_eq!(found(true), without);
}

/// A label that several rows of a dialog have is shown after the heading of its group.
#[test]
fn the_color_panel_lists_the_sliders_of_every_color_model() {
    let built = built_for(&listing());
    for slider in ["Red", "Cyan", "Tint"] {
        assert_eq!(label(&built, &format!("panel:color#{slider}")), format!("{slider}, in Color"));
    }
}

#[test]
fn a_label_that_needs_its_heading_is_shown_with_it() {
    let app = listing();
    let built = built_for(&app);
    for setting in ["Profile Mismatches: Ask When Opening", "Profile Mismatches: Ask When Pasting", "Missing Profiles: Ask When Opening"] {
        assert_eq!(label(&built, &format!("edit.colorSettings#{setting}")), format!("{setting}, in Color Settings"));
    }
    assert!(ranked(&built, "ask when pasting").iter().any(|found| found == "edit.colorSettings#Profile Mismatches: Ask When Pasting"));
    assert!(!built.by_id.contains_key("edit.colorSettings#Missing Profiles"), "a heading is no setting");

    let french = Lang::from_code("fr").unwrap();
    let entries = super::super::entries(&app, french);
    let shown = entry(&entries, "edit.colorSettings#Missing Profiles: Ask When Opening").label().as_str();
    let words = ["Missing Profiles:", "Ask When Opening"].map(|english| tr(french, english));
    assert!(shown.starts_with(&words.join(" ")) && words[1] != "Ask When Opening", "{shown}");
}

/// The fields of Scale, Shear and Offset Path are named by their dialogs' keys. Effect › Path › Offset Path has a
/// Miter Limit too, so both results name their window with its menu path.
#[test]
fn the_dialogs_that_name_fields_by_key_list_them() {
    let built = built_for(&listing());
    assert_eq!(label(&built, "object.path.offsetPath#Miter Limit"), "Miter Limit, in Object › Path › Offset Path");
    assert_eq!(label(&built, "effect:path.offsetPath#Miter Limit"), "Miter Limit, in Effect › Path › Offset Path");
    assert_eq!(label(&built, "object.scale#Horizontal %"), "Horizontal %, in Scale");
    assert_eq!(label(&built, "object.shear#Axis"), "Axis, in Shear");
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
    let miter = entry(&entries, "panel:stroke#Miter limit");
    assert!(miter.label().as_str().starts_with("Limite de pointe"), "the panel's word: {}", miter.label().as_str());
    let cap = entry(&entries, "effect:threeD.extrude#Cap");
    assert!(cap.label().as_str().starts_with("Fermeture"), "a solid's cap, not a stroke's: {}", cap.label().as_str());
    let ridges = entry(&entries, "effect:distort.zigZag#Ridges per segment");
    assert!(ridges.label().as_str().starts_with("Crêtes par segment"), "{}", ridges.label().as_str());
    assert_eq!(ridges.english().map(|l| l.as_str()), Some("Ridges per segment, in Zig Zag"), "an effect's own label, not its parameter");
}

/// A setting of a live-effect plug-in names its window by the plug-in's whole name, also when the name has ` › ` in it,
/// and by the manifest's own name in English. Two plug-ins with one name are told apart by their items' ids.
#[test]
fn a_plugins_setting_names_the_whole_plugin() {
    use vectorcraft_plugins::wat as tpl;
    let _names = crate::tests::SHARED_PLUGIN_NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let [glow, one, two] = ["test.ui.setting_glow", "test.ui.setting_twin_one", "test.ui.setting_twin_two"];
    let translated = |name: &str| format!(r#","translations":{{"en":{{"name":"{name}"}}}}"#);
    for (id, name, more) in
        [(glow, "Batch › Glow", translated("Set › Shine")), (one, "Soft › Haze", translated("Twin › Haze")), (two, "Twin › Haze", String::new())]
    {
        let params = r#"{"wiggle":{"type":"number","min":0,"max":10,"default":2}}"#;
        let manifest = format!(r#"{{"id":"{id}","name":"{name}","version":"1","kind":"effect","params":{params}{more}}}"#);
        vectorcraft_plugins::registry::install_bytes(&wat::parse_str(tpl::module(&manifest, tpl::ECHO, "", 1)).unwrap()).unwrap();
    }
    crate::i18n::set_current(Lang::EN);
    let entries = super::super::entries(&listing(), Lang::EN);
    for id in [glow, one, two] {
        vectorcraft_plugins::registry::remove(id);
    }
    let names = |id: &str| {
        let setting = entry(&entries, &format!("effect:plugin.{id}#Wiggle"));
        (setting.label().as_str().to_string(), setting.english().map(|l| l.as_str().to_string()).unwrap_or_default())
    };
    assert_eq!(names(glow), ("Wiggle, in Set › Shine".to_string(), "Wiggle, in Batch › Glow".to_string()));
    for (id, own) in [(one, "Soft › Haze"), (two, "Twin › Haze")] {
        let keyed = |name: &str| format!("Wiggle, in {name}… (effect:plugin.{id})");
        assert_eq!(names(id), (keyed("Twin › Haze"), keyed(own)));
    }
}

/// Danish translates the menu item and the plain title of Area Type Options differently, and the dialog shows the
/// menu item's words.
#[test]
fn a_generic_dialog_is_named_by_its_heading() {
    let danish = Lang::from_code("da").unwrap();
    let heading = crate::dialogs::command::heading_in(danish, "Area Type Options");
    let entries = super::super::entries(&listing(), danish);
    let columns = entries.iter().find(|e| id_of(e).starts_with("text.areaOptions#")).expect("a setting of the dialog");
    assert!(columns.label().as_str().contains(&heading), "{}", columns.label().as_str());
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
    let grouped = DIALOGS.iter().flat_map(|dialog| dialog.groups.iter().map(|(heading, labels)| (dialog.command, *heading, *labels)));
    let shared = SHARED.iter().map(|(target, _)| (target.to_string(), &[][..]));
    let parameters = PARAMETERS.iter().map(|(command, ..)| (command.to_string(), &[][..]));
    let tools = TOOL_OPTIONS.iter().map(|(tool, labels)| (format!("tool:{tool}"), *labels));
    let mut stale = Vec::new();
    for (target, labels) in panels.chain(dialogs).chain(shared).chain(parameters).chain(tools) {
        if !entries.iter().any(|e| id_of(e) == target) {
            stale.push(target.clone());
        }
        stale.extend(labels.iter().filter(|label| !written.contains(**label)).map(|label| format!("{target}: {label}")));
    }
    for (command, heading, labels) in grouped {
        let words = std::iter::once(&heading).chain(labels);
        stale.extend(words.filter(|word| !written.contains(**word)).map(|word| format!("{command}: {word}")));
    }
    for (command, _, keys) in PARAMETERS {
        stale.extend(keys.iter().filter(|key| !crate::dialogs::command::takes(command, key)).map(|key| format!("{command}: {key}")));
    }
    assert!(stale.is_empty(), "{stale:?}");
}
