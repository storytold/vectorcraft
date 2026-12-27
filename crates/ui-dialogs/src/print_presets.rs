//! What the presets manager reads of print presets; the app gives the details and carries out the buttons.

use serde_json::Value;
use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;

use crate::VectorcraftApp;
use crate::preset_manager::{ManagerAction, ManagerRow, Source};

/// The key of the Print Presets dialog.
pub const KEY: &str = "printPresets";

/// How the preset manager reads and changes print presets.
pub static SOURCE: Source = Source {
    key: KEY,
    title: || tl!("Print Presets").to_string(),
    actions: &[ManagerAction::New, ManagerAction::Edit, ManagerAction::Delete, ManagerAction::Import, ManagerAction::Export],
    editor: true,
    renames: false,
    rows,
    stored,
    detail: |app, name| app.print_preset_detail(name),
    run: |app, event, current| app.run_print_preset(event, current),
};

/// The list: [Default] (protected, translated; its name carries its brackets), then the saved presets.
pub fn rows(app: &VectorcraftApp) -> Vec<ManagerRow> {
    let default = ManagerRow { name: DEFAULT_PRESET.to_string(), label: tl!(DEFAULT_PRESET).to_string(), built_in: true };
    std::iter::once(default).chain(app.session().prefs.print_presets.iter().map(|p| ManagerRow::new(p.name.as_str(), false))).collect()
}

/// The stored settings of the preset `name`.
fn stored(app: &VectorcraftApp, name: &str) -> Value {
    app.session().print_preset_settings(name).and_then(|set| serde_json::to_value(set).ok()).unwrap_or_default()
}
