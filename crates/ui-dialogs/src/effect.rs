//! What the dialogs and panels of this crate use of the app's `dialogs::effect`.

use serde_json::Map;

/// Is `id` a Pathfinder effect whose only options are its Pathfinder Options (every one but Soft
/// Mix, which also has a Mixing Rate)?
pub(crate) fn has_only_pathfinder_options(id: &str) -> bool {
    vectorcraft_effects::takes_pathfinder_options(id)
        && vectorcraft_effects::default_params(id).is_some_and(|d| d.as_object().is_none_or(Map::is_empty))
}
