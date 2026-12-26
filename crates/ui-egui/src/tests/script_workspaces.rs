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
