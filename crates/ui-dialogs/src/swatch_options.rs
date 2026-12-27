//! What the dialogs and panels of this crate use of the app's `dialogs::swatch_options`.

use super::host::PreviewsOn as _;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog};

/// What a dialog says when the window has no dialog host to open it on.
pub const NO_WINDOW: &str = "no window";

/// The label of a row, without the colon the form adds.
pub fn field_label(text: &str) -> String {
    text.trim_end_matches(':').to_owned()
}

/// A hosted dialog for the command `key`, whose rows are `rows`: the one way the colour dialogs build theirs. One
/// that `previews` does so on `canvas`.
pub fn hosted(
    ctx: &egui::Context,
    key: &'static str,
    title: &str,
    fields: DialogFields,
    rows: Vec<Param>,
    previews: bool,
    canvas: Option<egui::Id>,
) -> HostedParamDialog {
    let title = title.to_owned();
    HostedParamDialog::new(ctx, key, fields, move |values| {
        ParamDialog::new(key, title.clone(), rows.clone()).values(Bind::bound(values)).previews_on(previews, canvas)
    })
}
