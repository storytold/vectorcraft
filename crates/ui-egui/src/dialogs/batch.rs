//! `ui.dialog.set` with several fields sets all of them or none ([`sets_all_or_none`]).

/// Writes `StackDialog::set_json_fields` of a dialog that keeps what its fields set in the listed members. The first
/// refused field puts each member back as it was before the batch, along with values `json_fields` leaves out or that
/// setting a field again would change.
macro_rules! sets_all_or_none {
    ($($($member:ident).+),+ $(,)?) => {
        fn set_json_fields(&mut self, ctx: &::egui::Context, fields: &[(String, ::serde_json::Value)]) -> Result<(), String> {
            let before = ($(::std::clone::Clone::clone(&self.$($member).+),)+);
            for (field, value) in fields {
                if let Err(refusal) = ::craft::ui::dialog::StackDialog::set_json_field(self, ctx, field, value.clone()) {
                    ($(self.$($member).+,)+) = before;
                    return Err(refusal);
                }
            }
            Ok(())
        }
    };
}

pub(crate) use sets_all_or_none;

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
