//! A script's workspace methods in the app: `app.saveWorkspace`, `switchWorkspace`,
//! `deleteWorkspace` and `resetWorkspace` answer while the script runs, and Window › Workspace
//! changes once the run ends without an error.

use serde_json::json;
use vectorcraft_engine::script::UiEvent;

use super::script_dialogs::app;
use crate::script_palettes::{self, with_palette};
use crate::workspaces::current_name;
use crate::{VectorcraftApp, menus, script_runs};

include!("../tests/support/tests/script_workspaces.rs");

/// A live workspace edit stops a queued reset or switch. A held key's temporary value leaves the script free to proceed.
#[test]
fn queued_workspace_changes_keep_live_option_edits() {
    use crate::shortcut_editor::PRESETS;
    use crate::workspaces::options;
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};

    let error = json!("The workspaces changed while the script ran, so its other changes to them were left out");
    let setup = || {
        let mut app = app();
        app.run("window.workspace.setOptions", json!({"grid": false, "smartGuides": true, "shortcutSet": PRESETS[0]})).unwrap();
        app
    };
    for source in ["app.resetWorkspace();", "app.switchWorkspace('Painting');"] {
        for (command, params, expected) in [
            ("view.grid", json!({}), json!({"grid": true, "smartGuides": true, "shortcutSet": PRESETS[0]})),
            ("view.snappingPreset", json!({"preset": "grid"}), json!({"grid": false, "smartGuides": false, "shortcutSet": PRESETS[0]})),
            ("shortcuts.preset", json!({"name": PRESETS[1]}), json!({"grid": false, "smartGuides": true, "shortcutSet": PRESETS[1]})),
        ] {
            let mut app = setup();
            start(&mut app, source);
            app.run(command, params).unwrap();
            finish(&mut app);
            assert_eq!(app.session.script_report().unwrap()["workspaceError"], error, "{source} {command}");
            assert_eq!(current_name(&app.ui), "Essentials");
            assert_eq!(options::listed(&app.ui), expected);
        }
    }

    let mut app = setup();
    start(&mut app, "app.resetWorkspace();");
    options::set_shared_switch(&mut app.ui, "smartGuides", false);
    finish(&mut app);
    assert_eq!(app.session.script_report().unwrap()["workspaceError"], error);
    assert_eq!(options::listed(&app.ui)["smartGuides"], true);
    assert!(!options::shared_switch(&app.ui, "smartGuides"));

    let mut app = setup();
    let ctx = app.ui_ctx.clone().unwrap();
    let held = CommandRef::with_params(crate::shortcuts::switches::WHILE_HELD, json!({"command": "view.grid"}));
    start(&mut app, "app.switchWorkspace('Painting'); app.resetWorkspace(); app.switchWorkspace('Essentials');");
    crate::shortcuts::run_fired(&mut app, &ctx, &Fired::new(held, FireSource::Key, FirePhase::Press, 0.0));
    assert!(app.ui.view.grid);
    finish(&mut app);
    assert_eq!(app.session.script_report().unwrap().get("workspaceError"), None);
    assert_eq!(current_name(&app.ui), "Essentials");
    assert_eq!(options::listed(&app.ui)["grid"], false);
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
