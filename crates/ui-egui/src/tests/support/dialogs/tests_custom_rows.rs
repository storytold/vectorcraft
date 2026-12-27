/// The width of the dialog named `title` once it has settled.
fn dialog_width(app: &mut VectorcraftApp, title: &str) -> f32 {
    settle(app);
    let out = frame(app, vec![]);
    let update = out.platform_output.accesskit_update.expect("an accessibility tree");
    let dialog = update.nodes.iter().find(|(_, node)| node.role() == Role::Dialog && node.label() == Some(title));
    let bounds = dialog.and_then(|(_, node)| node.bounds()).unwrap_or_else(|| panic!("the {title} dialog is open"));
    (bounds.x1 - bounds.x0) as f32
}
