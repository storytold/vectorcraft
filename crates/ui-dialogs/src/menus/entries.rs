//! What the dialogs and panels of this crate use of the app's `menus::entries`.

/// The View menu commands that the app runs itself, not the engine, and that can be steps of an
/// action ([`plays_in_app`]): Outline, Pixel Preview, Trim View, Presentation Mode and Screen Mode,
/// the zoom, fit and rotate view items, Keep Bounding Box Square to the Page, and the items that show
/// or hide, turn snapping on or off or set the guide angles and rotation steps. The saved-view slots are not among them.
pub const UI_STEP_COMMANDS: [&str; 38] = [
    "view.outline",
    "view.pixelPreview",
    "view.trimView",
    "view.presentation",
    "view.screenMode",
    "view.zoomIn",
    "view.zoomOut",
    "view.fitArtboard",
    "view.fitAll",
    "view.actualSize",
    "view.rotate",
    "view.rotateToSelection",
    "view.rotateReset",
    "view.edges",
    "view.artboards",
    "view.template",
    "view.rulers",
    "view.videoRulers",
    "view.boundingBox",
    crate::panels::transform::SQUARE_BOX,
    "view.textThreads",
    "view.gradientAnnotator",
    "view.cornerWidget",
    "view.livePaintGaps",
    "view.curvatureComb",
    "view.fontMetricGuides",
    "view.objectCenters",
    "view.guides",
    "view.smartGuides",
    "view.grid",
    "view.snapToGrid",
    "view.snapToPixel",
    "view.snapToPoint",
    "view.snapToGlyph",
    super::smart_guides::ANGLES,
    super::smart_guides::TICK_STEP,
    super::smart_guides::SHIFT_STEP,
    super::snapping_presets::COMMAND,
];

/// The Window menu commands that can be steps of an action: the items that show or hide a panel, the
/// Control bar, the Help Bar, the Contextual Task Bar and the toolbars, the Toolbars layout items,
/// and the items that switch to a workspace, reset it or open a built-in library. New Window, the
/// Arrange items and the User Defined library slots are not among them.
const WINDOW_STEP_COMMANDS: [&str; 17] = [
    "window.panel",
    "window.learn",
    "window.control",
    "window.helpBar",
    "window.taskBar",
    "window.quickPenToolbar",
    "window.toolbar",
    "window.toolbarAdvanced",
    "window.toolbarColumns",
    "window.toolbarCompact",
    "window.toolbar.custom",
    "window.workspace",
    "window.workspace.reset",
    "window.brushLibrary",
    "window.graphicStyleLibrary",
    "window.swatchLibrary",
    "window.symbolLibrary",
];

/// Whether a step that runs command `id` is a Window menu command ([`WINDOW_STEP_COMMANDS`]).
pub fn plays_from_window_menu(id: &str) -> bool {
    WINDOW_STEP_COMMANDS.contains(&id)
}

/// Whether a step that runs command `id` is a View or Window menu command that the app runs itself
/// ([`UI_STEP_COMMANDS`], [`WINDOW_STEP_COMMANDS`]). Action playback runs such a step on its own,
/// as its menu item runs it, and not inside `command.batch`.
pub fn plays_in_app(id: &str) -> bool {
    UI_STEP_COMMANDS.contains(&id) || super::smart_guides::option(id).is_some() || plays_from_window_menu(id)
}
