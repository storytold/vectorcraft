//! What the dialogs and panels of this crate use of the app's `placing`.

use serde_json::Value;

/// What a question a deferred paste waits on answered this pass.
pub enum Taken {
    /// The user answered; the value has the keys `command`, `params`, `deferred` and `asked`.
    Answered(Value),
    /// The question closed without an answer.
    Cancelled,
    /// The question is still open.
    Open,
}
