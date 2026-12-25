//! A script's workspace methods in the app: `app.saveWorkspace`, `switchWorkspace`,
//! `deleteWorkspace` and `resetWorkspace` answer while the script runs, and Window › Workspace
//! changes once the run ends without an error.

use serde_json::{Value, json};
use vectorcraft_engine::script::UiEvent;
use vectorcraft_engine::script::folder::Clock;

use super::script_dialogs::app;
use crate::script_palettes::{self, with_palette};
use crate::workspaces::{current_name, find};
use crate::{VectorcraftApp, menus, script_runs};

/// Starts `source` as File › Scripts › Other Script… starts it.
fn start(app: &mut VectorcraftApp, source: &str) {
    menus::run_ui_command(app, "ui.runScript", &json!({"source": source, "name": "w.js"})).unwrap().unwrap();
    assert!(app.session.script_running(), "{}", app.ui.status);
}

fn finish(app: &mut VectorcraftApp) {
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return;
        }
        script_runs::poll(app);
    }
    panic!("the script did not end");
}

fn log(app: &VectorcraftApp) -> Value {
    app.session.script_report().unwrap()["log"].clone()
}

#[test]
fn a_script_saves_switches_and_deletes_workspaces_when_it_ends() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Old"})).unwrap();
    app.ui.control_bar = !app.ui.control_bar;
    let bar = app.ui.control_bar;
    start(
        &mut app,
        "vc.log([app.saveWorkspace('Studio'), app.deleteWorkspace('Studio'), app.switchWorkspace('essentials'), app.deleteWorkspace('OLD'),\
         app.switchWorkspace('Old'), app.deleteWorkspace('Web'), app.saveWorkspace('Essentials')]);",
    );
    assert_eq!(current_name(&app.ui), "Old", "nothing changes before the run ends");
    finish(&mut app);
    // The current workspace and a built-in one cannot be deleted, and a built-in's name is not free.
    assert_eq!(log(&app), json!([[true, false, true, true, false, false, false]]));
    assert_eq!(current_name(&app.ui), "Essentials");
    assert_ne!(app.ui.control_bar, bar);
    assert!(find(&app.ui, "Old").is_none());
    // Studio keeps the bars as they were when the script saved it.
    app.run("window.workspace", json!({"name": "Studio"})).unwrap();
    assert_eq!(app.ui.control_bar, bar);
}

#[test]
fn a_script_resets_the_current_workspace() {
    let mut app = app();
    let saved = app.ui.control_bar;
    app.ui.control_bar = !saved;
    start(&mut app, "vc.log(app.resetWorkspace());");
    finish(&mut app);
    assert_eq!(log(&app), json!([true]));
    assert_eq!(app.ui.control_bar, saved);
}

#[test]
fn a_script_that_fails_leaves_the_workspaces() {
    let mut app = app();
    let before = app.ui.workspaces.clone();
    start(&mut app, "app.saveWorkspace('Studio'); app.switchWorkspace('Web'); throw new Error('stop');");
    finish(&mut app);
    assert_eq!(app.ui.workspaces, before);
}

/// The person can change the workspaces while a script runs: the first change that no longer fits is
/// left out with the ones after it, and the status bar and the run's report say why.
#[test]
fn changes_the_person_made_impossible_are_left_out_and_reported() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    start(&mut app, "app.saveWorkspace('First'); app.switchWorkspace('Essentials'); app.deleteWorkspace('Mine'); app.saveWorkspace('Last');");
    app.run("window.workspace.delete", json!({"name": "Mine"})).unwrap();
    finish(&mut app);
    assert!(find(&app.ui, "First").is_some());
    assert!(find(&app.ui, "Last").is_none());
    assert_eq!(current_name(&app.ui), "Essentials");
    let report = app.session.script_report().unwrap();
    assert_eq!(report["ok"], true);
    assert!(app.ui.status.contains("workspaces changed while the script ran"), "{}", app.ui.status);
    assert_eq!(report["workspaceError"], app.ui.status.as_str());
}

/// A reset acts on the workspace the script reset, not on the one the person went to meanwhile.
#[test]
fn a_reset_leaves_the_workspace_the_person_chose_meanwhile() {
    let mut app = app();
    start(&mut app, "app.resetWorkspace();");
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    app.ui.control_bar = !app.ui.control_bar;
    let edited = app.ui.control_bar;
    finish(&mut app);
    assert_eq!(current_name(&app.ui), "Mine");
    assert_eq!(app.ui.control_bar, edited);
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// A save under a name that was free does not replace the workspace the person gave it meanwhile.
#[test]
fn a_save_leaves_the_workspace_the_person_saved_under_its_name() {
    let mut app = app();
    start(&mut app, "app.saveWorkspace('Studio');");
    app.run("window.workspace.new", json!({"name": "Studio"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    let before = app.ui.workspaces.clone();
    finish(&mut app);
    assert_eq!(app.ui.workspaces, before);
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// The script's A B is a-b in its copy. The person's A-B, saved meanwhile, takes that id, so the
/// script's save and the delete by the id that rests on it are left out.
#[test]
fn a_delete_by_id_leaves_the_workspace_the_person_saved_under_that_id() {
    let mut app = app();
    start(&mut app, "vc.log([app.saveWorkspace('A B'), app.switchWorkspace('Essentials'), app.deleteWorkspace('a-b')]);");
    app.run("window.workspace.new", json!({"name": "A-B"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    assert_eq!(find(&app.ui, "A-B").map(|w| w.id.as_str()), Some("a-b"));
    let before = app.ui.workspaces.clone();
    finish(&mut app);
    assert_eq!(log(&app), json!([[true, true, true]]));
    assert_eq!(app.ui.workspaces, before);
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// The script's A B and A_B are a-b-2 and a-b-3 in its copy, beside the person's A-B. Once the person
/// deletes A-B they would be a-b and a-b-2, and the script's delete of a-b-2 would act on A_B.
#[test]
fn a_save_is_left_out_when_its_workspace_would_get_another_id() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "A-B"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    start(&mut app, "vc.log([app.saveWorkspace('A B'), app.saveWorkspace('A_B'), app.switchWorkspace('Essentials'), app.deleteWorkspace('a-b-2')]);");
    app.run("window.workspace.delete", json!({"name": "A-B"})).unwrap();
    let before = app.ui.workspaces.clone();
    finish(&mut app);
    assert_eq!(log(&app), json!([[true, true, true, true]]));
    assert_eq!(app.ui.workspaces, before);
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// A renamed workspace keeps its id, which switches to it and deletes it as its name does. A name to
/// save is refused when the id its workspace would get is another workspace's name.
#[test]
fn a_script_names_a_workspace_by_its_id() {
    let mut app = app();
    for (name, to) in [("Mine", "Keep"), ("Seed", "a-b")] {
        app.run("window.workspace.new", json!({"name": name})).unwrap();
        app.run("window.workspace.rename", json!({"name": name, "to": to})).unwrap();
    }
    start(
        &mut app,
        "vc.log([app.switchWorkspace('Mine'), app.saveWorkspace('A B'), app.switchWorkspace('Essentials'), app.deleteWorkspace('Mine'),\
         app.switchWorkspace('Keep')]);",
    );
    finish(&mut app);
    assert_eq!(log(&app), json!([[true, false, true, true, false]]));
    assert!(find(&app.ui, "Keep").is_none());
    assert!(find(&app.ui, "A B").is_none());
    assert_eq!(current_name(&app.ui), "Essentials");
}

/// The person saves Mine again, or deletes it and makes another Mine, while a script that acts on it
/// runs: the script's change and the ones after it are left out.
#[test]
fn a_change_leaves_the_workspace_the_person_saved_again() {
    for call in ["app.deleteWorkspace('Mine')", "app.saveWorkspace('Mine')", "app.switchWorkspace('Mine')"] {
        for delete_first in [false, true] {
            let mut app = app();
            app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
            app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
            start(&mut app, &format!("vc.log({call}); app.saveWorkspace('Last');"));
            if delete_first {
                app.run("window.workspace.delete", json!({"name": "Mine"})).unwrap();
            }
            app.ui.control_bar = !app.ui.control_bar;
            app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
            app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
            let before = app.ui.workspaces.clone();
            finish(&mut app);
            assert_eq!(log(&app), json!([true]), "{call}");
            assert_eq!(app.ui.workspaces, before, "{call}, deleted first: {delete_first}");
            assert!(app.session.script_report().unwrap()["workspaceError"].is_string(), "{call}");
        }
    }
}

/// The person renames Mine while a script that deletes or switches to it runs. Mine is still the id
/// of the renamed workspace, but the script's change and the ones after it are left out.
#[test]
fn a_change_leaves_the_workspace_the_person_renamed() {
    for call in ["app.deleteWorkspace('Mine')", "app.switchWorkspace('Mine')"] {
        let mut app = app();
        app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
        app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
        start(&mut app, &format!("vc.log({call}); app.saveWorkspace('Last');"));
        app.run("window.workspace.rename", json!({"name": "Mine", "to": "Keep"})).unwrap();
        assert_eq!(find(&app.ui, "Mine").map(|w| w.name.as_str()), Some("Keep"));
        let before = app.ui.workspaces.clone();
        finish(&mut app);
        assert_eq!(log(&app), json!([true]), "{call}");
        assert_eq!(app.ui.workspaces, before, "{call}");
        assert!(app.session.script_report().unwrap()["workspaceError"].is_string(), "{call}");
    }
}

/// The person sets the units of Mine, which it saves, while a script that deletes it runs: the delete
/// is left out.
#[test]
fn a_delete_leaves_the_workspace_the_person_gave_other_units() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    start(&mut app, "vc.log([app.switchWorkspace('Essentials'), app.deleteWorkspace('Mine')]);");
    app.run("window.workspace.setUnits", json!({"type": "millimeters"})).unwrap();
    finish(&mut app);
    assert_eq!(log(&app), json!([[true, true]]));
    assert_eq!(current_name(&app.ui), "Essentials");
    assert!(find(&app.ui, "Mine").is_some());
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// The person sets the units of the built-in workspace a script resets while it runs: the reset, which
/// would drop them, is left out.
#[test]
fn a_reset_leaves_the_built_in_workspace_the_person_gave_other_units() {
    let mut app = app();
    start(&mut app, "vc.log(app.resetWorkspace());");
    app.run("window.workspace.setUnits", json!({"type": "millimeters"})).unwrap();
    let units = app.ui.workspace_units;
    finish(&mut app);
    assert_eq!(log(&app), json!([true]));
    assert_ne!(units, Default::default());
    assert_eq!(app.ui.workspace_units, units);
    assert!(app.session.script_report().unwrap()["workspaceError"].is_string());
}

/// A switch keeps the units the person set while the script ran, so it is made with the ones after it.
#[test]
fn a_switch_away_and_back_keeps_the_units_the_person_set() {
    for name in ["Essentials", "Mine"] {
        let mut app = app();
        app.run("window.workspace.new", json!({"name": "Old"})).unwrap();
        app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
        app.run("window.workspace", json!({"name": name})).unwrap();
        start(&mut app, &format!("app.switchWorkspace('Web'); app.switchWorkspace('{name}'); app.deleteWorkspace('Old');"));
        app.run("window.workspace.setUnits", json!({"type": "millimeters"})).unwrap();
        let units = app.ui.workspace_units;
        finish(&mut app);
        assert!(app.session.script_report().unwrap().get("workspaceError").is_none(), "{name}: {}", app.ui.status);
        assert_eq!(current_name(&app.ui), name);
        assert_eq!(app.ui.workspace_units, units, "{name}");
        assert!(find(&app.ui, "Old").is_none(), "{name}");
    }
}

/// A rename to the name a workspace already has changes nothing, so the script's change is made.
#[test]
fn a_rename_to_the_same_name_keeps_the_scripts_change() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    start(&mut app, "app.switchWorkspace('Mine');");
    app.run("window.workspace.rename", json!({"name": "Mine", "to": "Mine"})).unwrap();
    finish(&mut app);
    assert_eq!(current_name(&app.ui), "Mine");
    assert!(app.session.script_report().unwrap().get("workspaceError").is_none(), "{}", app.ui.status);
}

/// A run's own saves are no change of the person's: its later calls act on what it saved.
#[test]
fn a_script_acts_on_the_workspaces_it_saved() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    start(
        &mut app,
        "app.saveWorkspace('Mine'); app.resetWorkspace(); app.saveWorkspace('New'); app.switchWorkspace('Mine'); app.deleteWorkspace('New');\
         app.switchWorkspace('Essentials'); app.deleteWorkspace('Mine'); app.saveWorkspace('Mine'); app.resetWorkspace();",
    );
    finish(&mut app);
    assert!(app.session.script_report().unwrap().get("workspaceError").is_none(), "{}", app.ui.status);
    assert_eq!(current_name(&app.ui), "Mine");
    assert!(find(&app.ui, "New").is_none());
}

/// Starts `chosen` after the startup script a.jsx, which holds `startup`. The folder's name ends in
/// `label`.
fn start_after(app: &mut VectorcraftApp, label: &str, startup: &str, chosen: &str) -> std::path::PathBuf {
    app.session.set_script_listing_clock(Clock::Fixed(std::time::Duration::ZERO));
    let dir = std::env::temp_dir().join(format!("vc-script-workspaces-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.jsx"), startup).unwrap();
    app.session.attach_startup_scripts_dir(dir.clone());
    app.run("prefs.set", json!({"key": "runStartupScripts", "value": true})).unwrap();
    start(app, chosen);
    dir
}

/// A script chosen after the startup scripts starts with the workspaces they left.
#[test]
fn a_queued_script_sees_the_workspaces_the_run_before_it_left() {
    let mut app = app();
    let startup = "app.saveWorkspace('Studio'); app.switchWorkspace('Essentials');";
    let dir = start_after(&mut app, "queued", startup, "vc.log(app.switchWorkspace('Studio'));");
    finish(&mut app);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(log(&app), json!([true]));
    assert_eq!(current_name(&app.ui), "Studio");
}

/// The message of the script that ends the round does not hide the change a startup script lost.
#[test]
fn a_startup_scripts_lost_change_stays_in_the_status_notes() {
    let mut app = app();
    app.run("window.workspace.new", json!({"name": "Mine"})).unwrap();
    app.run("window.workspace", json!({"name": "Essentials"})).unwrap();
    let dir = start_after(&mut app, "lost", "app.deleteWorkspace('Mine');", "vc.log(1);");
    app.run("window.workspace", json!({"name": "Mine"})).unwrap();
    finish(&mut app);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(log(&app), json!([1]));
    let (_, notes) = app.ui.status_notes.as_ref().expect("the round's notes");
    let lost: Vec<_> = notes.iter().filter(|n| n.contains("the current workspace can't be deleted")).collect();
    assert!(matches!(lost[..], [note] if note.starts_with("a.jsx: ")), "{notes:?}");
}

#[test]
fn a_palettes_button_switches_the_workspace() {
    let mut app = app();
    start(
        &mut app,
        "#targetengine tools\nvar p = new Window('palette', 'Tools'); var go = p.add('button', undefined, 'Go');\
         go.onClick = function () { app.switchWorkspace('Tracing'); }; p.show();",
    );
    finish(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    script_palettes::show(&mut app, &ctx);
    let id = app.session.script_palettes()[0].id;
    with_palette(&app, id, |w| w.give(UiEvent::Click(1))).unwrap();
    script_palettes::show(&mut app, &ctx);
    script_runs::poll(&mut app);
    finish(&mut app);
    assert_eq!(current_name(&app.ui), "Tracing");
}
