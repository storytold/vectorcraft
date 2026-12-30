//! The Selection tool's choices in the Control bar's Selection Options menu: which objects the selection box takes, what
//! a click picks and whether a double-click isolates. Each choice is a command that writes the preference itself, so the
//! menu, the Preferences window, `prefs.get` and `prefs.set` share one value.

use vectorcraft_engine::Prefs;
use vectorcraft_tools::MarqueeMode;

use super::{Value, VectorcraftApp, json};

/// The preference that holds the selection box's rule.
pub(crate) const BOX_RULE: &str = "marqueeSelection";

/// The section of the menu an option is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    /// Which objects the selection box takes: one of these is on.
    SelectionBox,
    /// What a click picks.
    Click,
    /// What a double-click does.
    DoubleClick,
}

/// The menu's sections in order, each with its heading. The last one follows a rule instead.
pub(crate) const SECTIONS: [(Section, Option<&str>); 3] =
    [(Section::SelectionBox, Some(tl_later!("Selection Box"))), (Section::Click, Some(tl_later!("Click to Select"))), (Section::DoubleClick, None)];

/// What an option's command does.
#[derive(Clone, Copy, Debug)]
enum Setting {
    /// Chooses the selection box's rule `mode`, saved as `value`, which `tip` describes.
    Rule { mode: MarqueeMode, value: &'static str, tip: &'static str },
    /// Turns the preference `key` on and off.
    Switch { key: &'static str, on: fn(&Prefs) -> bool },
}

/// A choice of the menu.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SelectionOption {
    /// The command.
    pub id: &'static str,
    /// The label of its row, in English.
    pub label: &'static str,
    /// The section its row is in.
    pub section: Section,
    setting: Setting,
}

impl SelectionOption {
    /// Whether the option is on, or is the rule in use.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        match self.setting {
            Setting::Rule { mode, .. } => prefs.marquee_mode() == mode,
            Setting::Switch { on, .. } => on(prefs),
        }
    }

    /// The preference that the option sets.
    pub(crate) fn key(&self) -> &'static str {
        match self.setting {
            Setting::Rule { .. } => BOX_RULE,
            Setting::Switch { key, .. } => key,
        }
    }

    /// The value [`BOX_RULE`] has when the option is the selection box's rule; `None` for a switch.
    pub(crate) fn rule(&self) -> Option<&'static str> {
        match self.setting {
            Setting::Rule { value, .. } => Some(value),
            Setting::Switch { .. } => None,
        }
    }

    /// The tooltip of its row, in English: what the choice does. A switch has the sentence the Preferences window
    /// shows for it.
    pub(crate) fn tip(&self) -> Option<&'static str> {
        match self.setting {
            Setting::Rule { tip, .. } => Some(tip),
            Setting::Switch { key, .. } => crate::prefs_dialog::description(key),
        }
    }
}

/// The rule `mode` of the selection box, saved as `value`.
const fn rule(id: &'static str, mode: MarqueeMode, value: &'static str, label: &'static str, tip: &'static str) -> SelectionOption {
    SelectionOption { id, label, section: Section::SelectionBox, setting: Setting::Rule { mode, value, tip } }
}

/// The switch for the preference `key`.
const fn switch(id: &'static str, key: &'static str, label: &'static str, section: Section, on: fn(&Prefs) -> bool) -> SelectionOption {
    SelectionOption { id, label, section, setting: Setting::Switch { key, on } }
}

/// The options, in the order the menu shows them.
pub(crate) static OPTIONS: [SelectionOption; 8] = [
    rule("selectionOptions.boxTouching", MarqueeMode::Touching, "touching", "Touching", tl_later!("The box selects every object it touches.")),
    rule(
        "selectionOptions.boxEnclosed",
        MarqueeMode::Enclosed,
        "enclosed",
        "Fully Enclosed",
        tl_later!("The box selects only the objects that are fully inside it."),
    ),
    rule(
        "selectionOptions.boxDirectional",
        MarqueeMode::Directional,
        "directional",
        "Drag Direction",
        tl_later!("Drag to the right to select only the objects fully inside the box, or to the left to select every object it touches."),
    ),
    switch("selectionOptions.objectByPathOnly", "objectSelectionByPathOnly", "Object Selection by Path Only", Section::Click, |p| {
        p.object_selection_by_path_only
    }),
    switch("selectionOptions.typeByPathOnly", "typeSelectionByPathOnly", "Type Object Selection by Path Only", Section::Click, |p| {
        p.type_selection_by_path_only
    }),
    switch("selectionOptions.insideUnfilledShapes", "selectInsideUnfilledShapes", "Select Inside Unfilled Shapes", Section::Click, |p| {
        p.select_inside_unfilled_shapes
    }),
    switch(
        "selectionOptions.blendsAndEnvelopesByArt",
        "selectBlendsAndEnvelopesByArt",
        "Select Blends and Envelopes by Artwork",
        Section::Click,
        |p| p.select_blends_and_envelopes_by_art,
    ),
    switch("selectionOptions.doubleClickToIsolate", "doubleClickToIsolate", "Double-Click to Isolate", Section::DoubleClick, |p| {
        p.double_click_to_isolate
    }),
];

/// Whether each of [`OPTIONS`] is on, in their order.
pub(crate) type States = [bool; 8];

/// [`States`] as `prefs` has them.
pub(crate) fn states(prefs: &Prefs) -> States {
    std::array::from_fn(|i| OPTIONS[i].is_on(prefs))
}

/// The option that command `id` sets.
pub(crate) fn option(id: &str) -> Option<&'static SelectionOption> {
    OPTIONS.iter().find(|option| option.id == id)
}

/// Runs the command of `option`: chooses its rule for the selection box, or turns its switch the other way. Returns the
/// rule or whether the switch is on. Choosing the saved rule again writes nothing.
pub(super) fn run(app: &mut VectorcraftApp, option: &SelectionOption, params: &Value) -> Result<Value, String> {
    takes_no_parameters(option.id, params)?;
    let prefs = &app.session.prefs;
    let (key, value) = match option.setting {
        Setting::Rule { value, .. } => (BOX_RULE, json!(value)),
        Setting::Switch { key, on } => (key, json!(!on(prefs))),
    };
    if key == BOX_RULE && value == prefs.marquee_selection.as_str() {
        crate::prefs_dialog::show_saved(app, key, &value);
        return Ok(value);
    }
    save_preference(app, key, value)
}

/// An error when command `id`, which takes no parameters, is given some.
pub(super) fn takes_no_parameters(id: &str, params: &Value) -> Result<(), String> {
    if !params.is_null() && params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err(format!("{id} takes no parameters"));
    }
    Ok(())
}

/// Sets the preference `key` to `value`, keeps it with the saved preferences, and returns it. The open Preferences window
/// shows it, except in a row edited there, which keeps the edit.
pub(super) fn save_preference(app: &mut VectorcraftApp, key: &str, value: Value) -> Result<Value, String> {
    app.run("prefs.set", json!({ "key": key, "value": value }))?;
    crate::prefs_dialog::snapshot(app);
    crate::prefs_dialog::show_saved(app, key, &value);
    Ok(value)
}
