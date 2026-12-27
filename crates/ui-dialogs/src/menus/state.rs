//! What the dialogs and panels of this crate use of the app's `menus::state`.

use crate::VectorcraftApp;

/// Can command `id` run now? An engine command asks the engine, a UI command the app's state;
/// none that would act on text an input method is still composing.
pub(crate) fn enabled(app: &VectorcraftApp, id: &str) -> bool {
    app.menus_state_enabled(id)
}
