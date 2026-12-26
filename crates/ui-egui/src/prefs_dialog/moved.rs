//! The preferences whose control is on a panel or in a dialog and that have no row in the Preferences window
//! ([`PrefControl::At`](vectorcraft_engine::cmd::prefscmds::PrefControl::At)). A search in the window still lists them,
//! each with a button that opens the panel or dialog, and command search lists them under it.

use craft::ui::buttons::Button;
use craft::ui::contract::Show as _;
use craft::ui::patterns::preferences::{GroupSpec, RowKind, RowSpec};
use serde_json::json;
use vectorcraft_engine::cmd::prefscmds::spec;

use super::model::{Live, intern, keywords};
use crate::VectorcraftApp;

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
}

/// The preferences a search leads from.
pub(crate) const MOVED: &[Moved] = &[Moved {
    key: "repeaterResizeChangesCount",
    target: "panel:repeater",
    button: tl_later!("Open Repeater"),
    place: tl_later!("The control is Resize Changes Copy Count in the Repeater panel."),
    description: tl_later!("With no Repeater selected, it sets how new Repeaters start. With one selected, it changes that Repeater only."),
}];

/// The entry of preference `key`.
pub(super) fn of(key: &str) -> Option<&'static Moved> {
    MOVED.iter().find(|moved| moved.key == key)
}

/// Can the panel or dialog open now?
fn can_open(app: &VectorcraftApp, moved: &Moved) -> bool {
    moved.target.starts_with("panel:") || crate::menus::enabled(app, moved.target)
}

/// Opens the panel, or brings it to the front, or opens the dialog.
pub(super) fn open(app: &mut VectorcraftApp, moved: &Moved) -> Result<(), String> {
    let opened = match moved.target.strip_prefix("panel:") {
        Some(panel) => crate::panel_docking::reveal_tool_panel(app, panel),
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

/// The button of `moved`'s row → whether it was pressed.
pub(super) fn button(ui: &mut egui::Ui, moved: &Moved) -> bool {
    Button::new(tl!(moved.button)).show(ui).clicked()
}
