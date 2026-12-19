//! The icons of the command buttons on toolbars made with New Toolbar, by button id, and the
//! command icon set: drawings that only these buttons show. The set is not registered when the app
//! starts. It is registered the first time a toolbar holds one of its commands: when one is added
//! ([`super::add_command`]), when a toolbar holding one is copied ([`super::duplicate`]), and when
//! toolbars holding one are read back ([`super::sanitize`]: the saved preferences at startup, and a
//! workspace switched to). It stays registered until the app quits.

use std::sync::Once;

use craft::ui::primitives::{AppIcons, register_app_icons};

/// The icons of menu commands that have one of their own in the app's sets, by button id, in one
/// section per menu. An icon is listed only where it stands for what the command does and no other
/// button here shows it.
pub(crate) const ICONS: &[(&str, &str)] = &[
    // File
    ("file.newDialog", "file-plus"),
    ("file.open", "folder-open"),
    ("file.save", "save"),
    ("file.print", "printer"),
    ("file.exportForScreens", "share-2"),
    // Edit
    ("edit.undo", "undo-2"),
    ("edit.redo", "redo-2"),
    ("edit.cut", "scissors"),
    ("edit.copy", "copy"),
    ("edit.paste", "clipboard-paste"),
    ("edit.clear", "trash-2"),
    ("edit.keyboardShortcuts", "keyboard"),
    ("edit.preferences", "settings"),
    // Object
    ("object.transformAgain", "loop"),
    ("object.move", "move"),
    ("object.rotate", "dc-rotate"),
    ("object.reflect", "flip-horizontal-2"),
    ("object.scale", "dc-scale"),
    ("object.shear", "dc-shear"),
    ("object.arrange.bringToFront", "dc-bring-to-front"),
    ("object.arrange.sendToBack", "dc-send-to-back"),
    ("object.group", "group"),
    ("object.ungroup", "ungroup"),
    ("object.lock", "lock"),
    ("object.unlockAll", "lock-open"),
    ("object.hide", "eye-off"),
    ("object.showAll", "eye"),
    ("object.mesh.create", "dc-mesh"),
    ("object.slice.make", "dc-slice"),
    ("object.path.smooth", "dc-smooth"),
    ("object.path.addAnchorPoints", "pen-tool-add"),
    ("object.objectsOnPath.attach", "dc-objects-on-path"),
    ("object.blend.make", "dc-blend"),
    ("object.envelope.makeWithWarp", "dc-warp"),
    ("path.join", "dc-join"),
    ("path.removeAnchors", "pen-tool-delete"),
    ("livePaint.make", "dc-live-bucket"),
    ("ui.cropImage", "crop"),
    ("artboard.convertToArtboards", "dc-artboard"),
    ("artboard.rearrange", "dc-rearrange"),
    ("graph.setType", "dc-graph-column"),
    ("addon.pathtools.cornerTool", "dc-corner-tool"),
    ("addon.pathtools.sharedEdgeTool", "dc-shared-edge"),
    // Type
    ("type.bold", "text_bold"),
    ("type.italic", "text_italic"),
    ("type.convertToAreaType", "dc-type-area"),
    ("type.orientation.horizontal", "dc-type"),
    ("type.orientation.vertical", "dc-type-vertical"),
    ("type.applyBullets", "dc-para-bullets"),
    ("type.applyNumbers", "dc-para-numbers"),
    ("type.hiddenCharacters", "pilcrow"),
    // Select
    ("select.object.slices", "dc-slice-select"),
    // View
    ("view.zoomIn", "zoom_in"),
    ("view.zoomOut", "zoom_out"),
    ("view.fitArtboard", "maximize-2"),
    ("view.rulers", "ruler"),
    ("view.grid", "grid-3x3"),
    ("view.guides", "dc-guide-vertical"),
    ("view.printTiling", "dc-print-tiling"),
    ("perspective.grid.show", "dc-perspective"),
    // Window
    ("window.newWindow", "app_window"),
    // Help
    ("help.commandPalette", "search"),
    ("help.discover", "dc-help"),
    ("help.checkForUpdates", "refresh"),
];

/// The drawings of [`COMMAND_ICONS`], by icon name, in the order of the names.
const COMMAND_DRAWINGS: &[(&str, &[u8])] = &[
    ("dc-bring-to-front", include_bytes!("../../../../assets/icons/dc-bring-to-front.svg")),
    ("dc-send-to-back", include_bytes!("../../../../assets/icons/dc-send-to-back.svg")),
];

/// The command icon set, for `register_app_icons`. It is drawn with the stroke width of the app's
/// own set ([`crate::icons::APP_ICONS`]).
pub(crate) static COMMAND_ICONS: AppIcons = AppIcons::new("vectorcraft-commands", Some(1.5), COMMAND_DRAWINGS);

/// Registers [`COMMAND_ICONS`] once.
static REGISTERED: Once = Once::new();

/// Whether the button for `id` shows an icon of [`COMMAND_ICONS`].
pub(crate) fn uses_command_icon(id: &str) -> bool {
    ICONS.iter().any(|(command, icon)| *command == id && COMMAND_DRAWINGS.iter().any(|(name, _)| name == icon))
}

/// Registers [`COMMAND_ICONS`] when one of the button ids `ids` shows one of its icons. The set
/// stays registered for the rest of the process; later calls do nothing.
pub(crate) fn register_for<'a>(ids: impl IntoIterator<Item = &'a str>) {
    if !REGISTERED.is_completed() && ids.into_iter().any(uses_command_icon) {
        REGISTERED.call_once(|| register_app_icons(&COMMAND_ICONS));
    }
}
