fn app() -> VectorcraftApp {
    VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default())
}

fn id_of(ui: &UiState, name: &str) -> String {
    find(ui, name).unwrap().id.clone()
}
