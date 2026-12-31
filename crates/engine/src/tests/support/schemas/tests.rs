fn schemas() -> Vec<(&'static str, &'static ParamSchema)> {
    command_specs().iter().filter_map(|c| Some((c.id, c.schema?))).collect()
}
