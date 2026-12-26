//! The switches of the Control bar's New Type Options menu, which shows with a Type tool: what new type starts with, and
//! what happens as you type or select a character. Each one is a command that turns its preference the other way, so the
//! menu, the Preferences window, `prefs.get` and `prefs.set` share one value.

use vectorcraft_engine::Prefs;

use super::selection_options::{save_preference, takes_no_parameters};
use super::{Value, VectorcraftApp, json};

/// A switch of the menu.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NewTypeOption {
    /// The command.
    pub id: &'static str,
    /// The label of its row, in English: the preference's own.
    pub label: &'static str,
    /// The preference it turns on and off.
    key: &'static str,
    /// Reads the preference.
    on: fn(&Prefs) -> bool,
}

/// The switches, in the order the menu shows them.
pub(crate) static OPTIONS: [NewTypeOption; 4] = [
    NewTypeOption {
        id: "newTypeOptions.placeholderText",
        label: "Fill New Type Objects With Placeholder Text",
        key: "placeholderText",
        on: |prefs| prefs.placeholder_text,
    },
    NewTypeOption {
        id: "newTypeOptions.autoSizeAreaType",
        label: "Auto Size New Area Type",
        key: "autoSizeAreaType",
        on: |prefs| prefs.auto_size_area_type,
    },
    NewTypeOption { id: "newTypeOptions.typedLists", label: "Start Lists From Typed Markers", key: "typedLists", on: |prefs| prefs.typed_lists },
    NewTypeOption {
        id: "newTypeOptions.characterAlternates",
        label: "Show Character Alternates",
        key: "showCharacterAlternates",
        on: |prefs| prefs.show_character_alternates,
    },
];

impl NewTypeOption {
    /// Whether the switch is on.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }

    /// The tooltip of its row, in English: the sentence the Preferences window shows for the preference.
    pub(crate) fn tip(&self) -> Option<&'static str> {
        crate::prefs_dialog::description(self.key)
    }
}

/// The switch that command `id` turns.
pub(crate) fn option(id: &str) -> Option<&'static NewTypeOption> {
    OPTIONS.iter().find(|option| option.id == id)
}

/// Runs the command of `option`: turns its preference the other way and returns whether it is on now. It takes no
/// parameters.
pub(super) fn run(app: &mut VectorcraftApp, option: &NewTypeOption, params: &Value) -> Result<Value, String> {
    takes_no_parameters(option.id, params)?;
    let on = !option.is_on(&app.session.prefs);
    save_preference(app, option.key, json!(on))
}
