//! `ui.dialog.set` with several fields sets all of them or none ([`sets_all_or_none`]).

pub(crate) use vectorcraft_ui_dialogs::batch::sets_all_or_none;

/// Sets `fields` on `dialog` in one batch, as `ui.dialog.set` does, and returns the refusal of a field it holds.
#[cfg(test)]
pub(crate) fn refused<D: craft::ui::dialog::StackDialog>(dialog: &mut D, fields: &[(&str, serde_json::Value)]) -> String {
    let fields: Vec<_> = fields.iter().map(|(field, value)| ((*field).to_owned(), value.clone())).collect();
    dialog.set_json_fields(&egui::Context::default(), &fields).expect_err("the dialog refuses a field of the batch")
}

/// [`refused`] on the open dialog of type `D`.
#[cfg(test)]
pub(crate) fn refused_in<D: craft::ui::dialog::StackDialog>(app: &crate::VectorcraftApp, fields: &[(&str, serde_json::Value)]) -> String {
    app.dialogs().expect("a window").with(|host| refused(host.get_mut::<D>().expect("the dialog is open"), fields))
}
