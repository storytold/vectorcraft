//! What the dialogs and panels of this crate use of the app's `prefs_dialog::moved`.

use crate::VectorcraftApp;

/// A preference changed on a panel or in a dialog. The texts are in English.
#[derive(Debug)]
pub struct Moved {
    /// The preference's key.
    pub key: &'static str,
    /// The command search result that opens the panel or dialog: `panel:<id>` or a command.
    pub target: &'static str,
    /// The label of the button that opens it.
    pub button: &'static str,
    /// Where the control is.
    pub place: &'static str,
    /// What the preference does.
    pub description: &'static str,
    /// The control's label, for one that not every page of its panel shows: its command search result opens the page.
    pub paged: Option<&'static str>,
}

/// The preferences a search leads from.
pub const MOVED: &[Moved] = &[
    Moved {
        key: "repeaterResizeChangesCount",
        target: "panel:repeater",
        button: tl_later!("Open Repeater"),
        place: tl_later!("The control is Resize Changes Copy Count in the Repeater panel."),
        description: tl_later!("With no Repeater selected, it sets how new Repeaters start. With one selected, it changes that Repeater only."),
        paged: None,
    },
    Moved {
        key: "repeaterCreateMode",
        target: "panel:repeater",
        button: tl_later!("Open Repeater"),
        place: tl_later!("The control is Create Mode in the Repeater panel menu."),
        description: tl_later!(
            "Make fills the largest path, text object or image you select, or the object you select first. Or it repeats every selected object, with no shape around the copies."
        ),
        paged: None,
    },
    Moved {
        key: "wireframesTraceStrokesAsLines",
        target: "panel:threeD",
        button: tl_later!("Open 3D and Materials"),
        place: tl_later!("The control is Trace Strokes as Single Lines, beside Expand as Wireframes in the 3D and Materials panel."),
        description: tl_later!(
            "Expand as Wireframes gives a stroked shape turned by Rotate as its own path, and one with Extrude & Bevel or Inflate as the solid inside its path. When off, and where that solid can't stand for the path (as with an open one), it gives both sides of the stroke. Revolve is the same either way."
        ),
        paged: Some("Trace Strokes as Single Lines"),
    },
    Moved {
        key: "swatchGroupFolders",
        target: "panel:swatches",
        button: tl_later!("Open Swatches"),
        place: tl_later!("The control is Open Swatch Color Groups as Folders in the Swatches panel menu."),
        description: tl_later!(
            "The Swatches panel shows each color group as a folder; click a folder or press Enter on it to see its swatches, and Back to return. Off, every color group shows its swatches in the list, all groups at once."
        ),
        paged: None,
    },
    Moved {
        key: "exportForScreensExtended",
        target: "file.exportForScreens",
        button: tl_later!("Open Export for Screens"),
        place: tl_later!("The control is More Options in Export for Screens, which needs an open document."),
        description: tl_later!(
            "Export for Screens also shows Export Preset with Save and Delete buttons, Folders in place of Create Sub-folders, Insert for filename tokens, Start at, an example file name and a Preset list for the format rows; off, it shows the standard controls only."
        ),
        paged: None,
    },
];

/// The entry of preference `key`.
pub fn of(key: &str) -> Option<&'static Moved> {
    MOVED.iter().find(|moved| moved.key == key)
}

/// What preference `key` does, for the tool tip of its control; empty for a preference not in [`MOVED`].
pub fn description(key: &str) -> &'static str {
    of(key).map_or("", |moved| tl!(moved.description))
}

/// Sets preference `key` from its control, as `prefs.set` does, and has the host write the preferences file now, as OK
/// in the Preferences window does.
pub(crate) fn set(app: &mut VectorcraftApp, key: &str, on: bool) -> Result<serde_json::Value, String> {
    app.prefs_dialog_moved_set(key, on)
}
