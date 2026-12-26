fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()))
}

/// Smart Guides, Snap to Grid and Enable Contextual Task Bar, the UI-only rows.
fn ui_rows(a: &VectorcraftApp) -> (bool, bool, bool) {
    (a.ui.view.smart_guides, a.ui.view.snap_to_grid, a.ui.task_bar)
}

fn set_ui_rows(a: &mut VectorcraftApp, rows: (bool, bool, bool)) {
    (a.ui.view.smart_guides, a.ui.view.snap_to_grid, a.ui.task_bar) = rows;
}

/// The Contextual Task Bar workspace `name` was left with.
fn left_task_bar(a: &VectorcraftApp, name: &str) -> bool {
    let id = &crate::workspaces::find(&a.ui, name).expect("a workspace").id;
    a.ui.workspaces.edited.get(id).expect("left").task_bar
}
