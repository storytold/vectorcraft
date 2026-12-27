//! What the dialogs and panels of this crate use of the app's `io::save`.

use crate::VectorcraftApp;

/// The web saves by downloading: no save panel, no folders.
pub(crate) fn is_web(app: &VectorcraftApp) -> bool {
    app.io_save_is_web()
}
