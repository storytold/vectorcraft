use super::options::FlattenOptions;
use super::{Deserialize, Serialize};

// ---------- presets ----------

/// A named set of flattener options: a built-in preset or a saved one
/// (`Prefs::flattener_presets` of vectorcraft-engine).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlattenerPreset {
    pub name: String,
    #[serde(default)]
    pub options: FlattenOptions,
}

/// The `format` of a presets file, also its extension.
pub const PRESET_FORMAT: &str = "vcflattener";

/// The extensions of presets files (opening one imports it).
pub const PRESET_EXTS: &[&str] = &[PRESET_FORMAT];

pub(super) fn saved_preset<'a>(saved: &'a [FlattenerPreset], name: &str) -> Option<&'a FlattenerPreset> {
    saved.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}
