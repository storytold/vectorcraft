fn effects(app: &VectorcraftApp, item: Option<usize>) -> Vec<vectorcraft_doc::Effect> {
    first_selected(app).unwrap().appearance.effects_at(item).cloned().unwrap_or_default()
}
