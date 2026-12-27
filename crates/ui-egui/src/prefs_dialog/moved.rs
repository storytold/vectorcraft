//! The preferences whose control is on a panel or in a dialog and that have no row in the Preferences window
//! ([`PrefControl::At`](vectorcraft_engine::cmd::prefscmds::PrefControl::At)). A search in the window still lists them,
//! each with a button that opens the panel or dialog, and command search lists them under it.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::Button;
use craft::ui::contract::Show as _;
use craft::ui::patterns::preferences::{GroupSpec, RowKind, RowSpec};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::prefscmds::spec;

use super::model::{Live, intern, keywords};
use crate::VectorcraftApp;
use crate::custom_toolbars::icons;

/// A preference changed on a panel or in a dialog. The texts are in English.
#[derive(Debug)]
pub(crate) struct Moved {
    pub(crate) key: &'static str,
    /// The command search result that opens the panel or dialog: `panel:<id>` or a command.
    pub(crate) target: &'static str,
    /// The label of the button that opens it.
    button: &'static str,
    /// Where the control is.
    place: &'static str,
    /// What the preference does.
    description: &'static str,
    /// The control's label, for one that not every page of its panel shows: its command search result opens the page.
    paged: Option<&'static str>,
}

/// The preferences a search leads from.
pub(crate) const MOVED: &[Moved] = &[
    Moved {
        key: "repeaterResizeChangesCount",
        target: "panel:repeater",
        button: tl_later!("Open Repeater"),
        place: tl_later!("The control is Resize Changes Copy Count in the Repeater panel."),
        description: tl_later!("With no Repeater selected, it sets how new Repeaters start. With one selected, it changes that Repeater only."),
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
pub(super) fn of(key: &str) -> Option<&'static Moved> {
    MOVED.iter().find(|moved| moved.key == key)
}

/// What preference `key` does, for the tool tip of its control; empty for a preference not in [`MOVED`].
pub(crate) fn description(key: &str) -> &'static str {
    of(key).map_or("", |moved| tl!(moved.description))
}

/// Sets preference `key` from its control, as `prefs.set` does, and has the host write the preferences file now, as OK
/// in the Preferences window does.
pub(crate) fn set(app: &mut VectorcraftApp, key: &str, on: bool) -> Result<Value, String> {
    let set = app.run("prefs.set", json!({ "key": key, "value": on }))?;
    super::snapshot(app);
    app.prefs_changed = true;
    Ok(set)
}

/// The param of `window.panel` that names the preference whose control a command search result opens.
const SETTING: &str = "setting";

/// The command of the search result for the setting `english` of the panel `target`, when it is a control that not every
/// page of the panel shows: the panel's own command with the preference to show ([`of_command`]). `english` is the
/// control's label or the preference's name.
pub(crate) fn setting_command(target: &str, english: &str) -> Option<CommandRef> {
    let names = |moved: &Moved| moved.paged == Some(english) || spec(moved.key).is_some_and(|sp| sp.label == english);
    let moved = MOVED.iter().find(|moved| moved.target == target && moved.paged.is_some() && names(moved))?;
    let panel = moved.target.strip_prefix("panel:")?;
    Some(CommandRef::with_params("window.panel", json!({ "panel": panel, SETTING: moved.key })))
}

/// The preference whose control `command` opens ([`setting_command`]).
pub(crate) fn of_command(command: &CommandRef) -> Option<&'static Moved> {
    if command.id != "window.panel" {
        return None;
    }
    of(command.params.get(SETTING)?.as_str()?)
}

/// The command of the panel that `command` opens, for the recent picks and the count of picks, which hold a setting's
/// window; any other command as it is.
pub(crate) fn window_command(command: &CommandRef) -> CommandRef {
    of_command(command).map_or_else(|| command.clone(), |moved| crate::keymap::command_of(moved.target))
}

/// Can the panel or dialog open now? No panel can in Presentation Mode, which hides them all.
fn can_open(app: &VectorcraftApp, moved: &Moved) -> bool {
    if moved.target.starts_with("panel:") { app.ui.screen_mode < 3 } else { crate::menus::enabled(app, moved.target) }
}

/// Opens the panel, or brings it to the front, or opens the dialog. The 3D and Materials panel opens on its first page,
/// which shows Expand as Wireframes for every 3D effect; Lighting never does.
pub(crate) fn open(app: &mut VectorcraftApp, moved: &Moved) -> Result<(), String> {
    let opened = match moved.target.strip_prefix("panel:") {
        Some(panel) => {
            let revealed = crate::panel_docking::reveal_tool_panel(app, panel);
            if panel == "threeD" && revealed.is_ok() {
                app.three_d.page = "object".into();
            }
            revealed
        }
        None => app.run(moved.target, json!({})),
    };
    opened.map(drop)
}

/// The rows a search adds to page `page`: the moved preferences of its category. `None` when it has none.
pub(super) fn group<'a>(live: &Live<'_>, page: &str) -> Option<GroupSpec<'a>> {
    let rows: Vec<_> = MOVED
        .iter()
        .filter_map(|moved| Some((moved, spec(moved.key)?)))
        .filter(|(_, sp)| sp.category == page)
        .map(|(moved, sp)| {
            let closes = tl!("The button applies your changes here and closes Preferences.");
            let help = intern([tl!(moved.place), closes, tl!(moved.description)].join("\n"));
            RowSpec::new(moved.key, tl!(sp.label), RowKind::Custom)
                .keywords(keywords(moved.key, sp.label))
                .enabled(can_open(live.app, moved))
                .help(help)
        })
        .collect();
    (!rows.is_empty()).then(|| GroupSpec::new(Some(tl!("On Panels and in Dialogs")), rows))
}

/// The icon of the panel or dialog that `moved`'s button opens: the panel's in the icon column, or the command's on a
/// toolbar.
pub(super) fn icon(moved: &Moved) -> Option<&'static str> {
    match moved.target.strip_prefix("panel:") {
        Some(panel) => crate::state::rail_panel(panel).map(|(_, _, icon)| icon),
        None => icons::ICONS.iter().find(|(command, _)| *command == moved.target).map(|(_, icon)| *icon),
    }
}

/// The button of `moved`'s row → whether it was pressed.
pub(super) fn button(ui: &mut egui::Ui, moved: &Moved) -> bool {
    let mut button = Button::new(tl!(moved.button));
    if let Some(icon) = icon(moved) {
        // A command's icon can be one of the set that only toolbars and the Properties panel register.
        icons::register_for([moved.target]);
        button = button.icon(IconId::new(icon));
    }
    button.show(ui).clicked()
}
