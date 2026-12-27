/// The values of the top dialog, a parameter dialog; empty when none is open.
pub(super) fn fields(app: &VectorcraftApp) -> DialogFields {
    app.dialogs()
        .and_then(|dialogs| {
            dialogs.with(|host| {
                let id = host.open_dialogs().last()?.id;
                host.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())
            })
        })
        .unwrap_or_default()
}
