//! The row menu's items on swatch and color group rows: which are enabled, and what the chosen one runs.

use craft::keymap::CommandRef;
use craft::ui::runtime::commands::{CommandState, CommandStates};

use super::*;

/// The row menu's item actions: Swatch Options…, Duplicate Swatch and Delete Swatch.
const ITEMS: [&str; 3] = ["options", "duplicate", "delete"];

/// The row menu's item actions on a color group: Edit or Apply Color Group…, Color Group Options…, Add to Library,
/// Ungroup Color Group and Delete Swatch.
const GROUP_ITEMS: [&str; 5] = ["editGroup", "groupOptions", "addToLibrary", "ungroup", "deleteGroup"];

/// The row menu's item actions on swatch `name`, each with whether it is enabled.
fn enabled(app: &VectorcraftApp, name: &str) -> Vec<(String, bool)> {
    let items = row_items(app, &index_of(app), &selected(app), &key_of(app, name));
    items.iter().filter_map(|e| e.value().filter(|id| ITEMS.contains(&id.as_str())).map(|id| (id.clone(), e.is_enabled()))).collect()
}

/// The row menu's item actions on color group `name`, each with whether it is enabled.
fn group_enabled(app: &VectorcraftApp, name: &str) -> Vec<(String, bool)> {
    let items = row_items(app, &index_of(app), &selected(app), &SwatchKey::Group(name.into()));
    items.iter().filter_map(|e| e.value().filter(|id| GROUP_ITEMS.contains(&id.as_str())).map(|id| (id.clone(), e.is_enabled()))).collect()
}

/// Whether the document has a color group named `name`.
fn has_group(app: &VectorcraftApp, name: &str) -> bool {
    doc(app).swatch_groups.iter().any(|g| g.name == name)
}

#[test]
fn group_row_items_run_on_the_clicked_group() {
    let confirm_key = crate::dialogs::confirm::KIND;
    let mut app = app();
    select_rows(&mut app, &["Grays"]);
    let (before, undo) = (doc(&app), undo_steps(&app));
    let want: Vec<(String, bool)> = GROUP_ITEMS.iter().map(|id| (id.to_string(), true)).collect();
    assert_eq!(group_enabled(&app, "Brights"), want, "a color group row lists its group actions, enabled");
    // The dialogs open on the clicked group, not the selected one, and change nothing.
    menu(&mut app, "Brights", "editGroup");
    let recolor = crate::dialogs::recolor::KIND;
    assert_eq!(dialog_field(&app, recolor, "group"), json!("Brights"));
    cancel(&mut app, recolor);
    menu(&mut app, "Brights", "groupOptions");
    let options = crate::dialogs::color_group_options::KIND;
    assert_eq!(dialog_field(&app, options, "name"), json!("Brights"));
    cancel(&mut app, options);
    assert_eq!((doc(&app), undo_steps(&app)), (before.clone(), undo), "opening a dialog changes nothing");
    // Ungroup keeps the group's swatches and takes one undo step.
    menu(&mut app, "Brights", "ungroup");
    assert!(!has_group(&app, "Brights") && has_group(&app, "Grays"));
    assert!(doc(&app).swatch("Bright Red").is_some(), "the swatches stay");
    assert_eq!(undo_steps(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(doc(&app), before);
    // Delete asks first and then removes only the clicked group in one undo step.
    menu(&mut app, "Brights", "deleteGroup");
    let (message, _, command) = crate::dialogs::confirm::open_question(&app).expect("Delete asks first");
    assert!(command == "swatch.delete" && message.contains("Brights") && !message.contains("Grays"), "{command}: {message}");
    assert_eq!(doc(&app), before);
    confirm(&mut app, confirm_key);
    assert!(!has_group(&app, "Brights") && has_group(&app, "Grays"));
    assert_eq!(undo_steps(&app), undo + 1);
}

/// Add to Library, in a color group's row menu and in the panel menu, adds the group to the current library as a color
/// theme and leaves the document as it is. A group of more than five colors is refused in the status bar. The panel
/// menu's row needs one color group selected.
#[test]
fn add_to_library_keeps_a_color_group_as_a_color_theme() {
    let themes = |app: &VectorcraftApp| {
        let all = app.session.libraries.all();
        all.iter().flat_map(|(_, l)| l.color_themes.iter().map(|t| (t.name.clone(), t.colors.len()))).collect::<Vec<_>>()
    };
    let menu_on = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        actions::menu_states(app, &mut states);
        states.get(&CommandRef::new("ui.swatches.addToLibrary")).is_some_and(CommandState::is_enabled)
    };
    let mut app = app();
    let (before, undo) = (doc(&app), undo_steps(&app));
    menu(&mut app, "Grays", "addToLibrary");
    assert!(themes(&app).is_empty() && app.session.libraries.all().is_empty(), "nine colors are too many");
    assert!(app.ui.status.contains("1 to 5 colors"), "{}", app.ui.status);
    menu(&mut app, "Brights", "addToLibrary");
    assert_eq!(themes(&app), [("Brights".to_string(), 5)]);
    menu(&mut app, "Brights", "addToLibrary");
    assert_eq!(themes(&app), [("Brights".to_string(), 5)], "not added twice");
    assert!(app.ui.status.contains("already has these colors as `Brights`"), "{}", app.ui.status);
    // The panel menu's row runs on the selected group.
    app.run("swatch.newGroup", json!({"name": "Duo", "colors": ["#112233", "#445566"]})).unwrap();
    let (made, steps) = (doc(&app), undo_steps(&app));
    for names in [&["Red"][..], &["Duo", "Brights"], &[]] {
        select_rows(&mut app, names);
        assert!(!menu_on(&app), "{names:?}");
    }
    select_rows(&mut app, &["Duo"]);
    assert!(menu_on(&app));
    actions::run(&mut app, "ui.swatches.addToLibrary", &json!({})).expect("the panel's row").unwrap();
    assert_eq!(themes(&app), [("Brights".to_string(), 5), ("Duo".to_string(), 2)]);
    assert_eq!((doc(&app), undo_steps(&app)), (made, steps), "the document is not edited");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!((doc(&app), undo_steps(&app)), (before, undo));
}

/// Open Swatch Color Groups as Folders in the panel menu turns the preference on and off, and its check mark follows
/// the preference. The document is not edited.
#[test]
fn the_panel_menu_turns_color_group_folders_on_and_off() {
    const ROW: &str = "ui.swatches.groupFolders";
    let checked = |app: &VectorcraftApp| {
        let mut states = CommandStates::new();
        actions::menu_states(app, &mut states);
        states.get(&CommandRef::new(ROW)).and_then(CommandState::is_checked)
    };
    let mut app = app();
    let rows = actions::menu_rows(&app);
    let listed = |row: &craft::ui::menu::PanelRow| matches!(row, craft::ui::menu::PanelRow::Command(command) if command.id == ROW);
    assert!(rows.iter().any(listed), "the panel menu has the row");
    let undo = undo_steps(&app);
    for on in [true, false] {
        assert_eq!((checked(&app), app.session.prefs.swatch_group_folders), (Some(!on), !on));
        actions::run(&mut app, ROW, &json!({})).expect("the panel's row").unwrap();
        assert_eq!((checked(&app), app.session.prefs.swatch_group_folders), (Some(on), on));
        assert!(app.take_prefs_changed(), "{on}: the host saves the preference now");
        assert_eq!(app.ui.engine_prefs["swatchGroupFolders"], json!(on));
    }
    assert_eq!(undo_steps(&app), undo);
}

/// The items are rebuilt each pass, so a group removed while its menu is open disables them, and a swatch's items
/// do nothing on a group row.
#[test]
fn a_group_removed_while_its_menu_is_open_disables_actions() {
    let mut app = app();
    let before = doc(&app);
    menu(&mut app, "Brights", "duplicate");
    assert_eq!(doc(&app), before, "a swatch item does nothing on a group row");
    app.run("swatch.ungroup", json!({"name": "Brights"})).unwrap();
    let items = group_enabled(&app, "Brights");
    assert_eq!(items.len(), GROUP_ITEMS.len());
    assert!(items.iter().all(|(_, on)| !*on), "{items:?}");
}

/// The options of a swatch or a group deleted while its menu is open do not open, and the status line shows why.
#[test]
fn options_of_a_removed_row_show_why_they_do_not_open() {
    let mut app = app();
    for (key, item, reason) in [
        (SwatchKey::Swatch("Removed Ink".into()), "options", "no swatch `Removed Ink`"),
        (SwatchKey::Group("Removed Inks".into()), "groupOptions", "no colour group `Removed Inks`"),
    ] {
        app.status("");
        menu_command(&mut app, &key, item);
        assert!(app.ui.status.contains(reason), "{item}: {}", app.ui.status);
    }
    assert!(open_dialogs(&app).is_empty(), "nothing opens");
}

/// Item `item` of swatch `name`'s row menu chosen.
fn menu(app: &mut VectorcraftApp, name: &str, item: &str) {
    let key = key_of(app, name);
    menu_command(app, &key, item);
}

#[test]
fn item_commands_run_on_the_clicked_swatch_and_paint_nothing() {
    let key = crate::dialogs::confirm::KIND;
    let mut app = app();
    select_rows(&mut app, &["Black"]);
    let (before, paint, undo) = (doc(&app), app.session.paint.fill.clone(), undo_steps(&app));
    let items = enabled(&app, "Red");
    assert_eq!(items.len(), ITEMS.len(), "{items:?}");
    assert!(items.iter().all(|(_, on)| *on), "every item is enabled on a user swatch: {items:?}");
    menu(&mut app, "Red", "options");
    assert_eq!(dialog_field(&app, KIND, "name"), json!("Red"));
    assert_eq!((doc(&app), undo_steps(&app)), (before.clone(), undo), "opening the dialog changes nothing");
    cancel(&mut app, KIND);
    menu(&mut app, "Red", "duplicate");
    assert_eq!(doc(&app).swatch("Red copy").map(|w| w.paint.clone()), doc(&app).swatch("Red").map(|w| w.paint.clone()));
    assert!(doc(&app).swatch("Black copy").is_none());
    assert_eq!(undo_steps(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(doc(&app), before);
    // Delete asks first; Cancel keeps the swatch, OK deletes only the clicked one.
    menu(&mut app, "Red", "delete");
    let (message, _, command) = crate::dialogs::confirm::open_question(&app).expect("Delete asks first");
    assert!(command == "swatch.delete" && message.contains("Red") && !message.contains("Black"), "{command}: {message}");
    assert_eq!((doc(&app), undo_steps(&app)), (before.clone(), undo));
    cancel(&mut app, key);
    assert_eq!(doc(&app), before);
    menu(&mut app, "Red", "delete");
    confirm(&mut app, key);
    assert!(doc(&app).swatch("Red").is_none() && doc(&app).swatch("Black").is_some());
    assert_eq!(undo_steps(&app), undo + 1);
    assert_eq!(app.session.paint.fill, paint, "a menu item does not apply the swatch's paint");
}

#[test]
fn reserved_swatches_have_disabled_item_actions() {
    let app = app();
    for name in ["[None]", REGISTRATION] {
        let items = enabled(&app, name);
        assert_eq!(items.len(), ITEMS.len(), "{name}");
        assert!(items.iter().all(|(_, on)| !*on), "{name}: {items:?}");
    }
}

/// The items are rebuilt each pass, so a swatch deleted while its menu is open disables them.
#[test]
fn a_swatch_deleted_while_its_menu_is_open_disables_actions() {
    let mut app = app();
    assert_eq!(enabled(&app, "Red"), ITEMS.map(|id| (id.to_string(), true)).to_vec());
    app.run("swatch.delete", json!({"name": "Red"})).unwrap();
    let items = enabled(&app, "Red");
    assert_eq!(items.len(), ITEMS.len());
    assert!(items.iter().all(|(_, on)| !*on), "{items:?}");
}

#[test]
fn make_gradient_from_selected_swatches_and_color_group() {
    use vectorcraft_color::Paint;
    let mut app = app();
    let has_make_gradient = |app: &VectorcraftApp, key: &SwatchKey| {
        row_items(app, &index_of(app), &selected(app), key).iter().any(|e| e.value().map(String::as_str) == Some("makeGradient"))
    };

    // One selected swatch does not offer Make Gradient.
    select_rows(&mut app, &["Red"]);
    assert!(!has_make_gradient(&app, &key_of(&app, "Red")));

    // Two selected solid swatches offer Make Gradient on a selected row, not on an unselected row.
    select_rows(&mut app, &["Red", "Black"]);
    assert!(has_make_gradient(&app, &key_of(&app, "Red")));
    assert!(has_make_gradient(&app, &key_of(&app, "Black")));
    assert!(!has_make_gradient(&app, &key_of(&app, "White")));

    let undo = undo_steps(&app);
    menu(&mut app, "Black", "makeGradient");
    assert_eq!(undo_steps(&app), undo + 1);
    let toasts = app.session.take_toasts();
    assert_eq!(toasts.len(), 1);
    assert_eq!(toasts[0].message, "Gradient added to the Swatches");
    assert_eq!(toasts[0].level, vectorcraft_engine::cmd::toast::Level::Success);
    let d = doc(&app);
    let sw = d.swatch("New Gradient Swatch 1").expect("gradient swatch created");
    let Paint::Gradient(gp) = &sw.paint else { panic!("expected gradient paint, got {:?}", sw.paint) };
    assert_eq!(gp.gradient.stops.len(), 2);
    assert_eq!(gp.gradient.stops[0].color, d.swatch("Red").unwrap().paint.color().unwrap());
    assert_eq!(gp.gradient.stops[1].color, d.swatch("Black").unwrap().paint.color().unwrap());
    drop(d);

    // A color group with 2+ solid swatches offers Make Gradient and uses its swatches in order.
    let group_key = SwatchKey::Group("Brights".into());
    assert!(has_make_gradient(&app, &group_key));
    let group_names: Vec<String> =
        doc(&app).swatch_groups.iter().find(|g| g.name == "Brights").unwrap().swatches.iter().map(|w| w.name.clone()).collect();
    assert!(group_names.len() >= 2);
    menu_command(&mut app, &group_key, "makeGradient");
    let d2 = doc(&app);
    let sw2 = d2.swatch("New Gradient Swatch 2").expect("group gradient swatch created");
    let Paint::Gradient(gp2) = &sw2.paint else { panic!("expected gradient paint, got {:?}", sw2.paint) };
    assert_eq!(gp2.gradient.stops.len(), group_names.len());
    for (stop, name) in gp2.gradient.stops.iter().zip(&group_names) {
        assert_eq!(stop.color, d2.swatch(name).unwrap().paint.color().unwrap(), "stop order mismatch for {name}");
    }
    drop(d2);

    // Selecting a color group alongside a swatch expands the group (deduped) in both menus.
    let bright_first = group_names[0].clone();
    select_rows(&mut app, &["Brights", "Black", &bright_first]);
    assert!(has_make_gradient(&app, &key_of(&app, "Black")));
    let mut states = craft::ui::runtime::commands::CommandStates::new();
    actions::menu_states(&app, &mut states);
    let make_ref = craft::keymap::CommandRef::new("ui.swatches.makeGradient");
    assert!(states.get(&make_ref).is_some_and(|s| s.is_enabled()));
    assert!(actions::menu_rows(&app).iter().any(|r| matches!(r, craft::ui::menu::PanelRow::Command(c) if c.id == "ui.swatches.makeGradient")));
    let _ = app.session.take_toasts();
    actions::run(&mut app, "ui.swatches.makeGradient", &json!({})).unwrap().unwrap();
    let toasts2 = app.session.take_toasts();
    assert_eq!(toasts2.len(), 1);
    assert_eq!(toasts2[0].message, "Gradient added to the Swatches");
    let d3 = doc(&app);
    let sw3 = d3.swatch("New Gradient Swatch 3").expect("panel menu gradient swatch created");
    let Paint::Gradient(gp3) = &sw3.paint else { panic!("expected gradient paint, got {:?}", sw3.paint) };
    let mut expected_mixed = group_names.clone();
    expected_mixed.push("Black".into());
    assert_eq!(gp3.gradient.stops.len(), expected_mixed.len());
    for (stop, name) in gp3.gradient.stops.iter().zip(&expected_mixed) {
        assert_eq!(stop.color, d3.swatch(name).unwrap().paint.color().unwrap(), "mixed stop order mismatch for {name}");
    }
    drop(d3);

    // A single selected swatch disables the panel menu's Make Gradient row.
    select_rows(&mut app, &["Red"]);
    let mut single_states = craft::ui::runtime::commands::CommandStates::new();
    actions::menu_states(&app, &mut single_states);
    assert!(single_states.get(&make_ref).is_some_and(|s| !s.is_enabled()));
}
