//! The wrapper of a prompt that gives a family of questions a dialog type of its own ([`wrapped_dialog`]).

use crate::VectorcraftApp;

/// Writes the `StackDialog` impl of a wrapper around `$inner` that forwards everything to it and
/// answers `$key` as its id and key. `StandardPrompt` derives its id from the kind of question and
/// the host keeps results per type, so each family of questions is a type of its own: taking one
/// family's answer never takes another's. With `|dialog| id` after the key, the id is that one.
#[macro_export]
macro_rules! wrapped_dialog {
    ($wrapper:ident, $inner:ty, $key:expr) => {
        $crate::confirm::wrapped_dialog!($wrapper, $inner, $key, |_dialog| ::craft::ui::dialog::dialog_id($key));
    };
    ($wrapper:ident, $inner:ty, $key:expr, |$dialog:ident| $id:expr) => {
        impl ::craft::ui::dialog::StackDialog for $wrapper {
            type Result = <$inner as ::craft::ui::dialog::StackDialog>::Result;

            fn id(&self) -> ::craft::ui::dialog::DialogId {
                let $dialog = self;
                $id
            }

            fn instance(&self) -> Option<::craft::ui::dialog::DialogId> {
                <$inner as ::craft::ui::dialog::StackDialog>::instance(&self.0)
            }

            fn key(&self) -> Option<&str> {
                Some($key)
            }

            fn show(
                &mut self,
                ui: &mut ::egui::Ui,
                stack: &::craft::ui::dialog::DialogStack,
            ) -> Option<::craft::ui::dialog::DialogResult<Self::Result>> {
                <$inner as ::craft::ui::dialog::StackDialog>::show(&mut self.0, ui, stack)
            }

            fn confirm(&mut self, ctx: &::egui::Context) -> Option<Self::Result> {
                <$inner as ::craft::ui::dialog::StackDialog>::confirm(&mut self.0, ctx)
            }

            fn held_state(&self) -> Option<::craft::ui::dialog::HeldOk> {
                <$inner as ::craft::ui::dialog::StackDialog>::held_state(&self.0)
            }

            fn json_fields(&self) -> Option<::serde_json::Value> {
                <$inner as ::craft::ui::dialog::StackDialog>::json_fields(&self.0)
            }

            fn set_json_field(&mut self, ctx: &::egui::Context, field: &str, value: ::serde_json::Value) -> Result<(), String> {
                <$inner as ::craft::ui::dialog::StackDialog>::set_json_field(&mut self.0, ctx, field, value)
            }

            fn cancelled(&mut self, ctx: &::egui::Context) {
                <$inner as ::craft::ui::dialog::StackDialog>::cancelled(&mut self.0, ctx)
            }

            fn preview_color(&mut self, key: &str, color: Option<::craft::theme::Srgba>) {
                <$inner as ::craft::ui::dialog::StackDialog>::preview_color(&mut self.0, key, color)
            }

            fn drawn_colors(&mut self, drawn: Option<::craft::ui::dialog::DrawnColors>) {
                <$inner as ::craft::ui::dialog::StackDialog>::drawn_colors(&mut self.0, drawn)
            }
        }
    };
}

pub use wrapped_dialog;

/// Ask `message` (with an optional `detail` line), both in the UI language; OK runs `command`
/// with `params`.
pub(crate) fn ask(app: &mut VectorcraftApp, message: &str, detail: &str, command: &str, params: serde_json::Value) {
    app.confirm_ask(message, detail, command, params)
}

/// Tell the user `message` (with an optional `detail` line), both in the UI language, in a dialog
/// they close. While another dialog is open (the message comes from work in the background) it
/// waits its turn instead of replacing it: neither what the user was doing there nor the message
/// is lost.
pub(crate) fn tell(app: &mut VectorcraftApp, message: &str, detail: &str) {
    app.confirm_tell(message, detail)
}

/// [`tell`] over the open dialog `parent`, at once: the message shows above it, and `parent` shows again when the
/// message closes.
pub(crate) fn tell_over(app: &mut VectorcraftApp, parent: craft::ui::dialog::DialogId, message: &str, detail: &str) {
    app.confirm_tell_over(parent, message, detail)
}
