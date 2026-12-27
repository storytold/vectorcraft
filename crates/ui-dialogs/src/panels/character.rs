//! What the dialogs and panels of this crate use of the app's `panels::character`.

use crate::VectorcraftApp;

/// Close the Type tool's typing session (one undo step) before another command edits the text.
/// Typing that isn't in the document yet is applied first; when it can't be kept, the error
/// shows and the session goes on.
pub(crate) fn end_typing(app: &mut VectorcraftApp) {
    app.panels_character_end_typing()
}
