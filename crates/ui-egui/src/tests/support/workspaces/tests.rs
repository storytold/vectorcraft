fn app() -> VectorcraftApp {
    VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default())
}

fn id_of(ui: &UiState, name: &str) -> String {
    find(ui, name).unwrap().id.clone()
}

fn units(app: &VectorcraftApp) -> UnitOverrides {
    app.ui.workspace_units
}

fn mm_type() -> UnitOverrides {
    UnitOverrides { type_size: Some(vectorcraft_doc::Unit::Millimeters), ..UnitOverrides::default() }
}
