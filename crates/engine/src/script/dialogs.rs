//! `app.showColorPicker`, whose dialog shows the session's active document. The other dialogs are
//! in [`vectorcraft_script::dialogs`].

use std::sync::Arc;

use vectorcraft_color::Color;
use vectorcraft_js::{Data, HostError};
pub use vectorcraft_script::dialogs::*;

use super::Host;

/// `app.showColorPicker(color)`: the Color Picker on `color`. It returns the color picked for OK,
/// and a new object of `color` for Cancel.
pub(super) fn show_color_picker(host: &Host, color: Color) -> Result<Data, HostError> {
    // During a slice the session holds the run's working copy, whose active document may be one
    // the script made; between slices the app sees the documents as they were before the run.
    let picker_document = host.session.borrow().active().map(|st| Arc::clone(&st.doc));
    let (cmyk_document, profiles) = picker_document
        .as_ref()
        .map_or((false, (None, None)), |doc| (doc.color_mode == crate::doc::ColorMode::Cmyk, crate::cmd::colormgmt::doc_profiles(doc)));
    let dialog = ScriptDialog {
        kind: DialogKind::ColorPicker,
        message: String::new(),
        title: None,
        error_icon: false,
        no_as_default: false,
        preset: String::new(),
        color: Some(color),
        cmyk_document,
        profiles,
        picker_document,
    };
    wait_or_answer(host, dialog)
}
