//! `ui.dialog.set` with several fields sets all of them or none ([`sets_all_or_none`]).

/// Writes `StackDialog::set_json_fields` of a dialog that keeps what its fields set in the listed members. The first
/// refused field puts each member back as it was before the batch, along with values `json_fields` leaves out or that
/// setting a field again would change.
#[macro_export]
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

pub use sets_all_or_none;
