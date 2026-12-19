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
    ("file.newFromTemplate", "dc-new-from-template"),
    ("file.open", "folder-open"),
    ("file.clearRecent", "dc-clear-recent"),
    ("file.reveal", "dc-show-in-folder"),
    ("file.close", "dc-close-document"),
    ("file.closeAll", "dc-close-all"),
    ("file.save", "save"),
    ("file.saveAs", "dc-save-as"),
    ("file.saveCopy", "dc-save-copy"),
    ("file.saveAsTemplate", "dc-save-as-template"),
    ("file.export.pdf", "dc-save-as-pdf"),
    ("document.exportForOffice", "dc-save-for-office"),
    ("file.revert", "dc-revert"),
    ("file.saveToFileAutomatically", "dc-autosave"),
    ("file.place", "dc-place"),
    ("file.exportForScreens", "share-2"),
    ("file.exportAs", "dc-export-as"),
    ("file.export.svg", "dc-export-svg"),
    ("file.export.png", "dc-export-png"),
    ("file.saveForWeb", "dc-save-for-web"),
    ("file.exportSelection", "dc-export-selection"),
    ("ui.packageDialog", "dc-package"),
    ("ui.checkScript", "dc-check-script"),
    ("ui.runScript", "dc-other-script"),
    ("file.documentSetup", "dc-document-setup"),
    ("file.info", "dc-file-info"),
    ("file.print", "printer"),
    ("ui.cutDialog", "dc-cutter"),
    // Edit
    ("edit.undo", "undo-2"),
    ("edit.redo", "redo-2"),
    ("edit.cut", "scissors"),
    ("edit.copy", "copy"),
    ("edit.paste", "clipboard-paste"),
    ("edit.pasteInFront", "dc-paste-in-front"),
    ("edit.pasteInBack", "dc-paste-in-back"),
    ("edit.pasteInPlace", "dc-paste-in-place"),
    ("edit.pasteOnAllArtboards", "dc-paste-on-all-artboards"),
    ("edit.pasteWithoutFormatting", "dc-paste-without-formatting"),
    ("edit.clear", "trash-2"),
    ("edit.findReplace", "dc-find-replace"),
    ("edit.findNext", "dc-find-next"),
    ("edit.autoSpellCheck", "dc-auto-spell-check"),
    ("ui.checkSpelling", "dc-check-spelling"),
    ("text.spelling.dictionary", "dc-custom-dictionary"),
    ("ui.recolorDialog", "dc-recolor-artwork"),
    ("ui.colorBalanceDialog", "dc-color-balance"),
    ("edit.colors.blendFrontToBack", "dc-blend-front-to-back"),
    ("edit.colors.blendHorizontally", "dc-blend-horizontally"),
    ("edit.colors.blendVertically", "dc-blend-vertically"),
    ("edit.colors.toCMYK", "dc-convert-to-cmyk"),
    ("edit.colors.toGrayscale", "dc-convert-to-grayscale"),
    ("ui.indexedColorDialog", "dc-indexed-color"),
    ("edit.colors.toRGB", "dc-convert-to-rgb"),
    ("edit.colors.invert", "dc-invert-colors"),
    ("edit.colors.overprintBlack", "dc-overprint-black"),
    ("ui.saturateDialog", "dc-saturate"),
    ("links.editOriginal", "dc-edit-original"),
    ("ui.flattenerPresetsDialog", "dc-flattener-presets"),
    ("ui.printPresetsDialog", "dc-print-presets"),
    ("ui.pdfPresetsDialog", "dc-pdf-presets"),
    ("ui.tracingPresetsDialog", "dc-tracing-presets"),
    ("ui.perspectivePresetsDialog", "dc-perspective-presets"),
    ("edit.colorSettings", "dc-color-settings"),
    ("edit.assignProfile", "dc-assign-profile"),
    ("view.refreshMonitorProfile", "dc-refresh-monitor-profile"),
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
    ("dc-assign-profile", include_bytes!("../../../../assets/icons/dc-assign-profile.svg")),
    ("dc-auto-spell-check", include_bytes!("../../../../assets/icons/dc-auto-spell-check.svg")),
    ("dc-autosave", include_bytes!("../../../../assets/icons/dc-autosave.svg")),
    ("dc-blend-front-to-back", include_bytes!("../../../../assets/icons/dc-blend-front-to-back.svg")),
    ("dc-blend-horizontally", include_bytes!("../../../../assets/icons/dc-blend-horizontally.svg")),
    ("dc-blend-vertically", include_bytes!("../../../../assets/icons/dc-blend-vertically.svg")),
    ("dc-bring-to-front", include_bytes!("../../../../assets/icons/dc-bring-to-front.svg")),
    ("dc-check-script", include_bytes!("../../../../assets/icons/dc-check-script.svg")),
    ("dc-check-spelling", include_bytes!("../../../../assets/icons/dc-check-spelling.svg")),
    ("dc-clear-recent", include_bytes!("../../../../assets/icons/dc-clear-recent.svg")),
    ("dc-close-all", include_bytes!("../../../../assets/icons/dc-close-all.svg")),
    ("dc-close-document", include_bytes!("../../../../assets/icons/dc-close-document.svg")),
    ("dc-color-balance", include_bytes!("../../../../assets/icons/dc-color-balance.svg")),
    ("dc-color-settings", include_bytes!("../../../../assets/icons/dc-color-settings.svg")),
    ("dc-convert-to-cmyk", include_bytes!("../../../../assets/icons/dc-convert-to-cmyk.svg")),
    ("dc-convert-to-grayscale", include_bytes!("../../../../assets/icons/dc-convert-to-grayscale.svg")),
    ("dc-convert-to-rgb", include_bytes!("../../../../assets/icons/dc-convert-to-rgb.svg")),
    ("dc-custom-dictionary", include_bytes!("../../../../assets/icons/dc-custom-dictionary.svg")),
    ("dc-cutter", include_bytes!("../../../../assets/icons/dc-cutter.svg")),
    ("dc-document-setup", include_bytes!("../../../../assets/icons/dc-document-setup.svg")),
    ("dc-edit-original", include_bytes!("../../../../assets/icons/dc-edit-original.svg")),
    ("dc-export-as", include_bytes!("../../../../assets/icons/dc-export-as.svg")),
    ("dc-export-png", include_bytes!("../../../../assets/icons/dc-export-png.svg")),
    ("dc-export-selection", include_bytes!("../../../../assets/icons/dc-export-selection.svg")),
    ("dc-export-svg", include_bytes!("../../../../assets/icons/dc-export-svg.svg")),
    ("dc-file-info", include_bytes!("../../../../assets/icons/dc-file-info.svg")),
    ("dc-find-next", include_bytes!("../../../../assets/icons/dc-find-next.svg")),
    ("dc-find-replace", include_bytes!("../../../../assets/icons/dc-find-replace.svg")),
    ("dc-flattener-presets", include_bytes!("../../../../assets/icons/dc-flattener-presets.svg")),
    ("dc-indexed-color", include_bytes!("../../../../assets/icons/dc-indexed-color.svg")),
    ("dc-invert-colors", include_bytes!("../../../../assets/icons/dc-invert-colors.svg")),
    ("dc-new-from-template", include_bytes!("../../../../assets/icons/dc-new-from-template.svg")),
    ("dc-other-script", include_bytes!("../../../../assets/icons/dc-other-script.svg")),
    ("dc-overprint-black", include_bytes!("../../../../assets/icons/dc-overprint-black.svg")),
    ("dc-package", include_bytes!("../../../../assets/icons/dc-package.svg")),
    ("dc-paste-in-back", include_bytes!("../../../../assets/icons/dc-paste-in-back.svg")),
    ("dc-paste-in-front", include_bytes!("../../../../assets/icons/dc-paste-in-front.svg")),
    ("dc-paste-in-place", include_bytes!("../../../../assets/icons/dc-paste-in-place.svg")),
    ("dc-paste-on-all-artboards", include_bytes!("../../../../assets/icons/dc-paste-on-all-artboards.svg")),
    ("dc-paste-without-formatting", include_bytes!("../../../../assets/icons/dc-paste-without-formatting.svg")),
    ("dc-pdf-presets", include_bytes!("../../../../assets/icons/dc-pdf-presets.svg")),
    ("dc-perspective-presets", include_bytes!("../../../../assets/icons/dc-perspective-presets.svg")),
    ("dc-place", include_bytes!("../../../../assets/icons/dc-place.svg")),
    ("dc-print-presets", include_bytes!("../../../../assets/icons/dc-print-presets.svg")),
    ("dc-recolor-artwork", include_bytes!("../../../../assets/icons/dc-recolor-artwork.svg")),
    ("dc-refresh-monitor-profile", include_bytes!("../../../../assets/icons/dc-refresh-monitor-profile.svg")),
    ("dc-revert", include_bytes!("../../../../assets/icons/dc-revert.svg")),
    ("dc-saturate", include_bytes!("../../../../assets/icons/dc-saturate.svg")),
    ("dc-save-as", include_bytes!("../../../../assets/icons/dc-save-as.svg")),
    ("dc-save-as-pdf", include_bytes!("../../../../assets/icons/dc-save-as-pdf.svg")),
    ("dc-save-as-template", include_bytes!("../../../../assets/icons/dc-save-as-template.svg")),
    ("dc-save-copy", include_bytes!("../../../../assets/icons/dc-save-copy.svg")),
    ("dc-save-for-office", include_bytes!("../../../../assets/icons/dc-save-for-office.svg")),
    ("dc-save-for-web", include_bytes!("../../../../assets/icons/dc-save-for-web.svg")),
    ("dc-send-to-back", include_bytes!("../../../../assets/icons/dc-send-to-back.svg")),
    ("dc-show-in-folder", include_bytes!("../../../../assets/icons/dc-show-in-folder.svg")),
    ("dc-tracing-presets", include_bytes!("../../../../assets/icons/dc-tracing-presets.svg")),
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
