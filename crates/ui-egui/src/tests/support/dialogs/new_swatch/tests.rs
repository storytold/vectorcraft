/// The names of the colors, gradients and patterns of library `name`.
fn library_items(app: &VectorcraftApp, name: &str) -> Vec<String> {
    let (_, lib) = app.session.libraries.all().iter().find(|(_, l)| l.name == name).unwrap_or_else(|| panic!("no library {name}"));
    lib.items().map(|(_, _, name)| name.to_owned()).collect()
}
