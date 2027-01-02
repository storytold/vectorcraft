//! Helpers that the tests of this crate share.

use serde_json::Value;
use vectorcraft_doc::Effect;

/// The effect `id` with `params`, switched on.
pub(crate) fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}
