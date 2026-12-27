//! The entries of What's New for the release [`RELEASE`].
//!
//! To announce a feature, add a [`Feature`] in its section, with an id that starts with the release, and two pictures of
//! the app, 432 × 288 pixels, in `assets/whats-new/`: `<name>-light.png` and `<name>-dark.png`. Its `Pull requests:`
//! comment names the ones it covers. The features of an earlier release go when the next one's come. `cargo xtask
//! whats-new` reads this file, and a release stops while the list is not for it.

use crate::font_studio::SettingsTab;
use crate::panels::option_rows;
use crate::{closed_docs, dialogs, panels};

/// The release the entries are for, as `MAJOR.MINOR`. Its patch releases show the same list.
pub(super) const RELEASE: &str = "0.28";

/// What an entry's Show Me opens.
#[derive(Clone, Copy, Debug)]
pub(super) enum Shows {
    /// Runs this command without params.
    Command(&'static str),
    /// Brings this panel into view.
    Panel(&'static str),
    /// Opens Preferences at this setting.
    Setting(&'static str),
    /// A panel whose controls for the feature a setting shows: Preferences at the setting while it is off, and the panel
    /// once it is on. `row` is the command of the panel menu's row for them, which also ends Hide Options.
    PanelWithSetting { panel: &'static str, setting: &'static str, row: &'static str },
    /// Chooses this tool and marks its button.
    Tool(&'static str),
    /// Chooses this tool and shows its options in the Control bar.
    BarTool(&'static str),
    /// Chooses the Artboard tool and shows its options in the Properties panel. Without an artboard the panel has none, so
    /// Preferences opens at this setting.
    ArtboardTool { setting: &'static str },
    /// Opens the options of this tool.
    ToolOptions(&'static str),
    /// Opens the Help panel at this menu command, which needs a selection or acts at once: Help tells where its menu row
    /// is.
    MenuRow(&'static str),
    /// Opens Create Font on this tab.
    CreateFont(SettingsTab),
}

impl Shows {
    /// The setting the entry is about. An entry whose setting is on or off has a Turn On switch.
    pub(super) fn setting(self) -> Option<&'static str> {
        match self {
            Shows::Setting(key) | Shows::PanelWithSetting { setting: key, .. } => Some(key),
            _ => None,
        }
    }
}

/// A new feature: its texts are the English ones, translated where the list is built.
pub(super) struct Feature {
    /// Kept in the settings to know the entry was seen, so it never changes.
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) line: &'static str,
    /// The app with the feature in use, in a light and in a dark theme, as PNG files.
    pub(super) pictures: [&'static [u8]; 2],
    pub(super) shows: Shows,
}

/// The entries of one heading.
pub(super) struct Section {
    pub(super) title: &'static str,
    pub(super) features: &'static [Feature],
}

/// The light and the dark picture of an entry.
macro_rules! pictures {
    ($name:literal) => {
        [
            include_bytes!(concat!("../../../../assets/whats-new/", $name, "-light.png")).as_slice(),
            include_bytes!(concat!("../../../../assets/whats-new/", $name, "-dark.png")).as_slice(),
        ]
    };
}

/// The entry the list has only while the window offers AI Enlarge.
pub(super) const AI_ENLARGE: &str = "0.28.aiEnlarge";
/// The entry the list has only in a build that reads AVIF.
pub(super) const AVIF: &str = "0.28.avif";

/// The entries of this version, in the order the list shows them.
pub(super) const SECTIONS: &[Section] = &[
    Section { title: tl_later!("Canvas and Drawing"), features: DRAWING },
    Section { title: tl_later!("Type and Fonts"), features: TYPE },
    Section { title: tl_later!("Color, Images and 3D"), features: COLOR },
    Section { title: tl_later!("Files"), features: FILES },
    Section { title: tl_later!("Workspace"), features: WORKSPACE },
];

const DRAWING: &[Feature] = &[
    Feature {
        // Pull requests: #12904.
        id: "0.28.infiniteCanvas",
        name: tl_later!("Infinite Canvas"),
        line: tl_later!("Draw as far out as you like. In New Document, set Canvas to Infinite under Advanced Options."),
        pictures: pictures!("infinite-canvas"),
        shows: Shows::Command("file.newDialog"),
    },
    Feature {
        // Pull requests: #12959.
        id: "0.28.pushTogether",
        name: tl_later!("Push Together"),
        line: tl_later!("Slide objects together until their outlines touch. Turn it on to show the buttons in the Align panel."),
        pictures: pictures!("push-together"),
        shows: Shows::PanelWithSetting { panel: "align", setting: "alignPushTogether", row: option_rows::PUSH_TOGETHER },
    },
    Feature {
        // Pull requests: #12864.
        id: "0.28.outsideEdges",
        name: tl_later!("Align to Outside Edges"),
        line: tl_later!("Put objects against the outside of the key object or the artboard. Turn it on to show the buttons in the Align panel."),
        pictures: pictures!("outside-edges"),
        shows: Shows::PanelWithSetting { panel: "align", setting: "alignOutsideEdges", row: option_rows::OUTSIDE_EDGES },
    },
    Feature {
        // Pull requests: #13287.
        id: "0.28.snappingPresets",
        name: tl_later!("Snapping Presets"),
        line: tl_later!("Change all the snapping switches at once for normal, grid, pixel or glyph work, in View › Snapping › Presets."),
        pictures: pictures!("snapping-presets"),
        shows: Shows::MenuRow("view.snappingPreset"),
    },
    Feature {
        // Pull requests: #13147.
        id: "0.28.levelGuides",
        name: tl_later!("Level Guides While Rotating"),
        line: tl_later!("With Smart Guides on, a guide appears when an edge of the object is level or upright as you rotate it."),
        pictures: pictures!("level-guides"),
        shows: Shows::Setting("rotationLevelGuides"),
    },
    Feature {
        // Pull requests: #13602.
        id: "0.28.pathLength",
        name: tl_later!("Path Length Panel"),
        line: tl_later!("See how long the selected paths are. Type another length to scale them to it."),
        pictures: pictures!("path-length"),
        shows: Shows::Panel(panels::path_length::ID),
    },
    Feature {
        // Pull requests: #13358.
        id: "0.28.duplicateLinked",
        name: tl_later!("Duplicate Linked"),
        line: tl_later!("Object › Duplicate Linked turns art into a symbol and adds a second copy, so that one edit changes both."),
        pictures: pictures!("duplicate-linked"),
        shows: Shows::MenuRow("symbol.duplicateLinked"),
    },
    Feature {
        // Pull requests: #14183.
        id: "0.28.blobBrushVariations",
        name: tl_later!("Blob Brush Variations"),
        line: tl_later!("Let the size, angle and roundness of the Blob Brush change at random or with your pen."),
        pictures: pictures!("blob-brush"),
        shows: Shows::ToolOptions("blobBrush"),
    },
    Feature {
        // Pull requests: #13881.
        id: "0.28.hexGrid",
        name: tl_later!("Repeater Hex Grid"),
        line: tl_later!("Repeat a shape in a hexagon grid with the same gap on all sides."),
        pictures: pictures!("hex-grid"),
        shows: Shows::Panel(panels::repeater::ID),
    },
];

const TYPE: &[Feature] = &[
    // The web build has no Fonts panel.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14444.
        id: "0.28.fontsPanel",
        name: tl_later!("Fonts Panel"),
        line: tl_later!("Browse free fonts with your own text as the sample, and install them without leaving the app."),
        pictures: pictures!("fonts-panel"),
        shows: Shows::Panel(panels::FONTS_ID),
    },
    Feature {
        // Pull requests: #13707.
        id: "0.28.compareFonts",
        name: tl_later!("Compare Fonts"),
        line: tl_later!("See the selected text in two to six fonts side by side on the canvas, and click the one to keep."),
        pictures: pictures!("compare-fonts"),
        shows: Shows::MenuRow(dialogs::compare_fonts::CMD),
    },
    Feature {
        // Pull requests: #3458.
        id: "0.28.ruby",
        name: tl_later!("Ruby Text"),
        line: tl_later!("Set small readings above or beside characters. Turn it on to show the Ruby section in the Character panel."),
        pictures: pictures!("ruby"),
        shows: Shows::PanelWithSetting { panel: "character", setting: "showEastAsianOptions", row: option_rows::EAST_ASIAN },
    },
    // A web page cannot read the folder beside a document.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #13662.
        id: "0.28.documentFonts",
        name: tl_later!("Document Fonts"),
        line: tl_later!("Turn it on to use the fonts in the Fonts folder beside a document as it opens. Nothing is installed."),
        pictures: pictures!("document-fonts"),
        shows: Shows::Setting("loadDocumentFonts"),
    },
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #13683.
        id: "0.28.similarFonts",
        name: tl_later!("Similar Fonts to Download"),
        line: tl_later!("When none of your fonts match some lettering, the Retype panel lists fonts like it that you can download."),
        pictures: pictures!("similar-fonts"),
        shows: Shows::Panel(panels::retype::ID),
    },
    Feature {
        // Pull requests: #14887.
        id: "0.28.fontFromArt",
        name: tl_later!("Create Font from Your Artwork"),
        line: tl_later!("Select the letters you drew and add them all to your font as characters in one step."),
        pictures: pictures!("font-from-art"),
        shows: Shows::CreateFont(SettingsTab::Glyphs),
    },
    Feature {
        // Pull requests: #14883.
        id: "0.28.autoKern",
        name: tl_later!("Auto Space and Kern"),
        line: tl_later!("Space and kern a whole font in one step, on the Kerning tab of Create Font."),
        pictures: pictures!("auto-kern"),
        shows: Shows::CreateFont(SettingsTab::Kerning),
    },
    // The web build cannot install a font.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14462, #14516.
        id: "0.28.installFont",
        name: tl_later!("Install Your Font"),
        line: tl_later!("Install the font you draw in Create Font, and set type in it right away."),
        pictures: pictures!("install-font"),
        shows: Shows::CreateFont(SettingsTab::Glyphs),
    },
];

const COLOR: &[Feature] = &[
    Feature {
        // Pull requests: #12918, #13072.
        id: "0.28.materialLibrary",
        name: tl_later!("3D Material Library"),
        line: tl_later!("Cover 3D objects in wood, marble, stone and more from the 3D and Materials panel."),
        pictures: pictures!("material-library"),
        shows: Shows::Command("ui.threeDMaterials"),
    },
    Feature {
        // Pull requests: #14168.
        id: "0.28.materialExport",
        name: tl_later!("3D Export with Materials"),
        line: tl_later!("Export 3D Object keeps the materials of the library in glTF, USDZ, USDA and OBJ files."),
        pictures: pictures!("material-export"),
        shows: Shows::Panel(panels::three_d::ID),
    },
    // The web build cannot run the model.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14928.
        id: AI_ENLARGE,
        name: tl_later!("AI Enlarge in Image Trace"),
        line: tl_later!("Small pictures are enlarged before the trace, for cleaner edges. It needs an ArtCraft sign-in and uses no credits."),
        pictures: pictures!("ai-enlarge"),
        shows: Shows::Panel("imageTrace"),
    },
    Feature {
        // Pull requests: #13991.
        id: "0.28.convertToCmy",
        name: tl_later!("Convert to CMY"),
        line: tl_later!("Edit › Edit Colors › Convert to CMY mixes colors from cyan, magenta and yellow, with no black ink."),
        pictures: pictures!("convert-to-cmy"),
        shows: Shows::MenuRow("edit.colors.toCMY"),
    },
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14158.
        id: "0.28.pickOutside",
        name: tl_later!("Pick Colors Outside the Window"),
        line: tl_later!("Press in the document with the Eyedropper, and let go outside the window to pick a color on the screen."),
        pictures: pictures!("pick-outside"),
        shows: Shows::Tool("eyedropper"),
    },
    Feature {
        // Pull requests: #15203.
        id: "0.28.slimSwatchStrip",
        name: tl_later!("Slim Swatch Strip"),
        line: tl_later!("Drag the Swatch Strip narrow to keep your swatches in one column beside the drawing."),
        pictures: pictures!("swatch-strip"),
        shows: Shows::Panel(panels::swatch_strip::ID),
    },
];

const FILES: &[Feature] = &[
    Feature {
        // Pull requests: #11518.
        id: "0.28.freehand",
        name: tl_later!("FreeHand Files"),
        line: tl_later!("Open drawings from FreeHand 8 to 11 with their layers, paths and type to edit."),
        pictures: pictures!("freehand"),
        shows: Shows::MenuRow("file.open"),
    },
    // The web build does not read AVIF.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14072.
        id: AVIF,
        name: tl_later!("AVIF Images"),
        line: tl_later!("Open AVIF pictures, or place them in a document, linked or embedded."),
        pictures: pictures!("avif"),
        shows: Shows::MenuRow("file.place"),
    },
];

const WORKSPACE: &[Feature] = &[
    Feature {
        // Pull requests: #13062.
        id: "0.28.actionStudio",
        name: tl_later!("Action Studio"),
        line: tl_later!("Press Record, and what you do becomes a list of steps. Play them again, group them, or save them as an action."),
        pictures: pictures!("action-studio"),
        shows: Shows::Panel(panels::action_studio::ID),
    },
    Feature {
        // Pull requests: #12867.
        id: "0.28.bookmarks",
        name: tl_later!("History Bookmarks"),
        line: tl_later!("Keep a state of your drawing with a name, a note and a picture, and go back to it from the History panel."),
        pictures: pictures!("bookmarks"),
        shows: Shows::Panel("history"),
    },
    Feature {
        // Pull requests: #14913.
        id: "0.28.reopenClosed",
        name: tl_later!("Reopen Closed Document"),
        line: tl_later!("Bring back a document you closed, with its undo steps and unsaved changes, from the File menu."),
        pictures: pictures!("reopen-closed"),
        shows: Shows::MenuRow(closed_docs::LAST),
    },
    Feature {
        // Pull requests: #13351.
        id: "0.28.quickActions",
        name: tl_later!("Quick Actions Panel"),
        line: tl_later!("Keep the buttons for what you have selected in a panel of their own."),
        pictures: pictures!("quick-actions"),
        shows: Shows::Panel(panels::properties::QUICK_ACTIONS_ID),
    },
    Feature {
        // Pull requests: #14152, #14176, #15075.
        id: "0.28.libraryThemes",
        name: tl_later!("Library Color Themes and Text"),
        line: tl_later!("Keep color groups and text in your libraries, and use them in any document."),
        pictures: pictures!("library-themes"),
        shows: Shows::Panel("libraries"),
    },
    Feature {
        // Pull requests: #13889.
        id: "0.28.toolIconSize",
        name: tl_later!("Tool Icon Size"),
        line: tl_later!("Make the tools larger while the rest of the window keeps its size."),
        pictures: pictures!("tool-icon-size"),
        shows: Shows::Setting("toolIconSize"),
    },
    Feature {
        // Pull requests: #15151, #15194, #15215, #15252.
        id: "0.28.toolSettings",
        name: tl_later!("Settings Beside Your Tools"),
        line: tl_later!(
            "The Control bar has the settings of the Pen, Direct Selection, Curvature and Scissors tools. Others are in the options of their tool."
        ),
        pictures: pictures!("tool-settings"),
        shows: Shows::BarTool("pen"),
    },
    Feature {
        // Pull requests: #15205.
        id: "0.28.smartGuidesMenu",
        name: tl_later!("Smart Guides Menu"),
        line: tl_later!("Choose which guides, labels and angles appear, from a menu in the status bar, the Control bar and View."),
        pictures: pictures!("smart-guides-menu"),
        shows: Shows::MenuRow("view.smartGuides"),
    },
    Feature {
        // Pull requests: #15067, #15110, #15116, #15173.
        id: "0.28.optionsNearby",
        name: tl_later!("Grid, Artboard and Angle Controls"),
        line: tl_later!(
            "Properties has Grid Options, Constrain Angle and the Artboard tool's options, the zoom menu has Print Size, and panel menus show hidden buttons."
        ),
        pictures: pictures!("artboard-options"),
        shows: Shows::ArtboardTool { setting: "moveLockedWithArtboard" },
    },
];
