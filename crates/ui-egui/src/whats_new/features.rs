//! The entries of What's New for the release [`RELEASE`].
//!
//! To announce a feature, add a [`Feature`] in its section, with an id that starts with the release, and two pictures of
//! the app, 432 × 288 pixels, in `assets/whats-new/`: `<name>-light.png` and `<name>-dark.png`. Its `Pull requests:`
//! comment names the ones it covers. The features of an earlier release go when the next one's come. `cargo xtask
//! whats-new` reads this file, and a release stops while the list is not for it.

use crate::font_studio::SettingsTab;
use crate::{addons, closed_docs, dialogs, panels};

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
    /// Chooses this tool and marks its button.
    Tool(&'static str),
    /// Opens the options of this tool.
    ToolOptions(&'static str),
    /// Opens the Help panel at this menu command, which needs a selection or acts at once: Help tells where its menu row
    /// is.
    MenuRow(&'static str),
    /// Opens the Help panel at the Effect menu's row of this effect, which needs a selection.
    EffectRow(&'static str),
    /// Opens Create Font on this tab.
    CreateFont(SettingsTab),
}

/// When the list has an entry. Two entries that take each other's place have the same id, unless the list can change from
/// one to the other while the app runs and their pictures differ: a drawn picture is kept under the id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum When {
    /// Shows in every window.
    Always,
    /// The Eyedropper can pick a color outside the window.
    #[cfg(not(target_arch = "wasm32"))]
    ScreenColors,
    /// The Eyedropper cannot pick a color outside the window.
    NoScreenColors,
    /// The build reads AVIF.
    Avif,
    /// The build does not read AVIF.
    NoAvif,
}

/// A new feature: its texts are the English ones, translated where the list is built.
pub(super) struct Feature {
    /// Kept in the settings to know the entry was seen, so it never changes.
    pub(super) id: &'static str,
    /// The entry's name as an English translation key.
    pub(super) name: &'static str,
    /// The entry's description as an English translation key.
    pub(super) line: &'static str,
    /// The app with the feature in use, in a light and in a dark theme, as PNG files.
    pub(super) pictures: [&'static [u8]; 2],
    /// What the Show Me button opens.
    pub(super) shows: Shows,
    /// The setting the entry's Turn On switch changes: one that is off by default.
    pub(super) turn_on: Option<&'static str>,
    /// When the list includes the entry.
    pub(super) when: When,
    /// Whether the entry has a New mark until the list has shown it. An entry about a feature the version before had
    /// already has none.
    pub(super) marked_new: bool,
}

/// What most entries have in common.
const FEATURE: Feature =
    Feature { id: "", name: "", line: "", pictures: [&[], &[]], shows: Shows::Command(""), turn_on: None, when: When::Always, marked_new: true };

/// The entries of one heading.
pub(super) struct Section {
    /// The section heading as an English translation key.
    pub(super) title: &'static str,
    /// The entries under this heading, in display order.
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

/// The entries of this version, in the order the list shows them.
pub(super) const SECTIONS: &[Section] = &[
    Section { title: tl_later!("Try These First"), features: FIRST },
    Section { title: tl_later!("Drawing"), features: DRAWING },
    Section { title: tl_later!("Type and Color"), features: TYPE_AND_COLOR },
    Section { title: tl_later!("Everyday"), features: EVERYDAY },
    Section { title: tl_later!("Files"), features: FILES },
];

const FIRST: &[Feature] = &[
    Feature {
        // Pull requests: #15782.
        id: "0.28.mockup",
        name: tl_later!("Mockup"),
        line: tl_later!(
            "Lay your artwork on a mug, a shirt or a poster in a photo. Drag the corners to fit the surface, and bend it in the Mockup panel. You can still edit the artwork."
        ),
        pictures: pictures!("mockup"),
        shows: Shows::Panel(panels::mockup::ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #12918, #13072, #14445.
        id: "0.28.materialsAndReflections",
        name: tl_later!("3D Materials and Reflections"),
        line: tl_later!(
            "Cover 3D objects in wood, marble, stone and more. Environment, on the Lighting tab of a 3D effect, sets what a surface reflects, such as a sunset."
        ),
        pictures: pictures!("reflections"),
        shows: Shows::Command("ui.threeDMaterials"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14462, #14516, #14883, #14887.
        id: "0.28.drawingsToFont",
        name: tl_later!("Turn Your Drawings into a Font"),
        #[cfg(not(target_arch = "wasm32"))]
        line: tl_later!(
            "Select the letters you drew, set the character for each, and add them all to a font. Create Font also spaces and kerns the font, and installs it."
        ),
        // The web build cannot install a font.
        #[cfg(target_arch = "wasm32")]
        line: tl_later!(
            "Select the letters you drew, set the character for each, and add them all to a font. Create Font also spaces and kerns the font."
        ),
        pictures: pictures!("drawn-font"),
        shows: Shows::CreateFont(SettingsTab::Glyphs),
        ..FEATURE
    },
    Feature {
        // Pull requests: #15580.
        id: "0.28.fitTextToPath",
        name: tl_later!("Fit Text to Path"),
        line: tl_later!(
            "Select a text object, choose Type › Fit Text to Path and click a path. The text runs along it, and the path keeps its look."
        ),
        pictures: pictures!("fit-text"),
        shows: Shows::MenuRow("type.fitTextToPath"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14720, #15127.
        id: "0.28.newEffects",
        name: tl_later!("New Effects"),
        line: tl_later!(
            "Vector Bevel gives shapes and type a carved edge that you can still change. Six Artistic effects, such as Neon Glow and Plastic Wrap, now follow the tones and edges of your art."
        ),
        pictures: pictures!("new-effects"),
        shows: Shows::EffectRow("stylize.vectorBevel"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #12959, #14811.
        id: "0.28.shapesFitTogether",
        name: tl_later!("Shapes That Fit Together"),
        line: tl_later!(
            "The Shared Points tool moves a corner or an edge in every shape that shares it. Turn on Push Together to get buttons in the Align panel that slide objects until they touch."
        ),
        pictures: pictures!("shared-points"),
        shows: Shows::Tool("sharedPoints"),
        turn_on: Some("alignPushTogether"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #12863, #13093, #13095, #13105, #13106, #13117, #13146, #13148, #13149, #13150, #13152, #13155.
        // Pull requests: #13159, #13161, #13162, #13163, #13164, #13889, #13944, #13945, #13946, #13947, #14363.
        // Pull requests: #15617.
        id: "0.28.iconsAndCursors",
        name: tl_later!("New Icons and Cursors"),
        line: tl_later!(
            "Hundreds of icons are redrawn, and the tools have new cursors. Many more menu commands show an icon on your own toolbars. Tool Icon Size makes the tools larger."
        ),
        pictures: pictures!("new-icons"),
        shows: Shows::Setting("toolIconSize"),
        ..FEATURE
    },
];

const DRAWING: &[Feature] = &[
    Feature {
        // Pull requests: #12904.
        id: "0.28.infiniteCanvas",
        name: tl_later!("Infinite Canvas"),
        line: tl_later!("Draw as far out as you like. In New Document, set Canvas to Infinite under Advanced Options."),
        pictures: pictures!("infinite-canvas"),
        shows: Shows::Command("file.newDialog"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #12065, #12066, #12067, #13881, #13943.
        id: "0.28.repeater",
        name: tl_later!("Repeater"),
        line: tl_later!(
            "Repeat art in a grid, hexagons, rings, a spiral or at random, and keep changing it. Object › Repeat › Convert to Symbol Set turns the copies into symbols that you can move, scale and tint with the symbolism tools."
        ),
        pictures: pictures!("repeater"),
        shows: Shows::Panel(panels::repeater::ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14183, #14452.
        id: "0.28.livelierBrushes",
        name: tl_later!("Livelier Brushes"),
        line: tl_later!(
            "The size, angle and roundness of the Blob Brush can change at random or with your pen. Calligraphic, Art and Pattern brush strokes follow the Width tool."
        ),
        pictures: pictures!("brushes"),
        shows: Shows::ToolOptions("blobBrush"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13358.
        id: "0.28.duplicateLinked",
        name: tl_later!("Duplicate Linked"),
        line: tl_later!("Object › Duplicate Linked turns art into a symbol and adds a second copy, so that one edit changes both."),
        pictures: pictures!("duplicate-linked"),
        shows: Shows::MenuRow("symbol.duplicateLinked"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13147, #13924, #14038.
        id: "0.28.smarterGuides",
        name: tl_later!("Smarter Guides"),
        line: tl_later!(
            "Level Guides While Rotating, a part of View › Smart Guides, shows when an edge is level or upright. Art you drag snaps to where it touches a curve, or two at once. Points also snap to the middle of a segment."
        ),
        pictures: pictures!("smarter-guides"),
        shows: Shows::Setting("rotationLevelGuides"),
        turn_on: Some("rotationLevelGuides"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13641, #13654.
        id: "0.28.sliceShapes",
        name: tl_later!("Slice Shapes"),
        line: tl_later!(
            "Cut a piece out of a parametric shape. Set Slice Start and Slice End in the panel, or drag the handles of the Parametric Shape tool. Reverse Slice keeps the other part."
        ),
        pictures: pictures!("slices"),
        shows: Shows::Panel(addons::pathtools::shape::ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #12479.
        id: "0.28.centerline",
        name: tl_later!("Centerline"),
        line: tl_later!(
            "Turn filled shapes into strokes along their middle. Select them and choose Object › Plug-ins › Path Precision Tools › Centerline. Variable Width keeps the thick and thin parts of strokes with open ends."
        ),
        pictures: pictures!("centerline"),
        shows: Shows::MenuRow(addons::pathtools::CENTERLINE),
        marked_new: false,
        ..FEATURE
    },
];

const TYPE_AND_COLOR: &[Feature] = &[
    // The web build has no Fonts panel and downloads no fonts.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #13614, #14444.
        id: "0.28.freeFonts",
        name: tl_later!("Free Fonts in the App"),
        line: tl_later!(
            "Browse free fonts in the Fonts panel with your own text as the sample, and install them. Missing Fonts offers downloads for the fonts a document lacks."
        ),
        pictures: pictures!("fonts-panel"),
        shows: Shows::Panel(panels::FONTS_ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13471, #13683, #13707.
        id: "0.28.findFont",
        name: tl_later!("Find the Right Font"),
        #[cfg(not(target_arch = "wasm32"))]
        line: tl_later!(
            "Compare Fonts shows your text in two to six fonts on the canvas. The Retype panel looks for the font in a picture, and lists similar fonts to download."
        ),
        #[cfg(target_arch = "wasm32")]
        line: tl_later!("Compare Fonts shows your text in two to six fonts on the canvas. The Retype panel looks for the font in a picture."),
        pictures: pictures!("compare-fonts"),
        shows: Shows::MenuRow(dialogs::compare_fonts::CMD),
        ..FEATURE
    },
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #14152, #14158, #15203.
        id: "0.28.colorsAtHand",
        name: tl_later!("Colors Close at Hand"),
        line: tl_later!(
            "Press in the document with the Eyedropper, and let go outside the window to pick a color on the screen. The Swatch Strip can be one column wide, and libraries keep color themes."
        ),
        pictures: pictures!("pick-outside"),
        shows: Shows::Tool("eyedropper"),
        when: When::ScreenColors,
        ..FEATURE
    },
    Feature {
        // Pull requests: #14152, #15203.
        id: "0.28.swatchStrip",
        name: tl_later!("Colors Close at Hand"),
        line: tl_later!("Drag the Swatch Strip narrow to keep your swatches in one column. Libraries keep color themes for any document."),
        pictures: pictures!("swatch-strip"),
        shows: Shows::Panel(panels::swatch_strip::ID),
        when: When::NoScreenColors,
        ..FEATURE
    },
    Feature {
        // Pull requests: #14633.
        id: "0.28.swatchGradients",
        name: tl_later!("Gradients from Your Swatches"),
        line: tl_later!("Select two or more color swatches, or a group of them, and choose Make Gradient in the menu of the Swatches panel."),
        pictures: pictures!("swatch-gradient"),
        shows: Shows::Panel("swatches"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14625.
        id: "0.28.cleanerTrace",
        name: tl_later!("Cleaner Image Trace"),
        line: tl_later!("Turn on Variable Width in the Image Trace panel to keep the widths of lines you trace as strokes."),
        pictures: pictures!("image-trace"),
        shows: Shows::Panel("imageTrace"),
        ..FEATURE
    },
];

const EVERYDAY: &[Feature] = &[
    Feature {
        // Pull requests: #12867, #14913.
        id: "0.28.getWorkBack",
        name: tl_later!("Get Your Work Back"),
        line: tl_later!(
            "File › Reopen Closed Document › Last Closed brings back a document with its undo steps and unsaved changes. Bookmark a state in the History panel to go back to it later."
        ),
        pictures: pictures!("reopen-closed"),
        shows: Shows::MenuRow(closed_docs::LAST),
        ..FEATURE
    },
    // The web build saves by downloading, so it makes no automatic saves.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #12081.
        id: "0.28.autosave",
        name: tl_later!("Autosave"),
        line: tl_later!(
            "Turn on Save Changes to File Automatically, and the app saves the .vectorcraft document in front every few minutes. Save a new document yourself the first time, in the .vectorcraft format."
        ),
        pictures: pictures!("autosave"),
        shows: Shows::Setting("saveToFileAutomatically"),
        turn_on: Some("saveToFileAutomatically"),
        marked_new: false,
        ..FEATURE
    },
    Feature {
        // Pull requests: #13062.
        id: "0.28.actionStudio",
        name: tl_later!("Action Studio"),
        line: tl_later!("Press Record, and what you do becomes a list of steps. Play them again, group them, or save them as an action."),
        pictures: pictures!("action-studio"),
        shows: Shows::Panel(panels::action_studio::ID),
        ..FEATURE
    },
    // A web page has one window.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        id: "0.28.dragBetweenWindows",
        name: tl_later!("Drag Art Between Windows"),
        line: tl_later!("Give a document a window of its own with Window › Arrange › Float in Window, and drag art from one window to another."),
        pictures: pictures!("drag-windows"),
        shows: Shows::MenuRow("window.arrange.floatInWindow"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13351.
        id: "0.28.quickActions",
        name: tl_later!("Quick Actions Panel"),
        line: tl_later!("Keep the buttons for what you have selected in a panel of their own."),
        pictures: pictures!("quick-actions"),
        shows: Shows::Panel(panels::properties::QUICK_ACTIONS_ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #13588.
        id: "0.28.findSetting",
        name: tl_later!("Find Any Setting"),
        line: tl_later!("Turn it on, and Help › Search Commands also finds settings inside panels, dialogs and Preferences."),
        pictures: pictures!("find-setting"),
        shows: Shows::Setting("searchFindsSettings"),
        turn_on: Some("searchFindsSettings"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14469.
        id: "0.28.touchControls",
        name: tl_later!("Touch Controls"),
        line: tl_later!(
            "The Touch workspace has a Document Bar with larger artboard and zoom buttons. To show it in any workspace, choose Document Bar in the Window menu."
        ),
        pictures: pictures!("document-bar"),
        shows: Shows::MenuRow("window.documentBar"),
        ..FEATURE
    },
];

const FILES: &[Feature] = &[
    // The browser gives a web page the whole file.
    #[cfg(not(target_arch = "wasm32"))]
    Feature {
        // Pull requests: #15920, #15929, #15933.
        id: "0.28.biggerFiles",
        name: tl_later!("Open Bigger Files"),
        line: tl_later!(
            "Large PSD, EPS and CDR files need less memory to open, because the app reads them from disk in parts. When the progress window shows, Continue in Background lets you keep working."
        ),
        pictures: pictures!("bigger-files"),
        shows: Shows::MenuRow("file.open"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14843.
        id: "0.28.exportEach",
        name: tl_later!("Export Every Object at Once"),
        line: tl_later!("File › Export Selection as Multiple Assets makes an asset of each object you select, ready to export in one go."),
        pictures: pictures!("export-assets"),
        shows: Shows::MenuRow("file.exportSelectionMultiple"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14168.
        id: "0.28.modelExport",
        name: tl_later!("3D Models for Other Apps"),
        line: tl_later!(
            "Export 3D Object puts the 3D objects you select in the Asset Export panel, which writes glTF, USDZ, USDA and OBJ files. A file has the parts of your materials that its format supports."
        ),
        pictures: pictures!("model-export"),
        shows: Shows::Panel(panels::three_d::ID),
        ..FEATURE
    },
    Feature {
        // Pull requests: #11518.
        id: "0.28.freehand",
        name: tl_later!("FreeHand Files"),
        line: tl_later!("Open drawings from FreeHand 8 to 11 with their layers, paths and type to edit."),
        pictures: pictures!("freehand"),
        shows: Shows::MenuRow("file.open"),
        ..FEATURE
    },
    Feature {
        // Pull requests: #14072, #15013.
        id: "0.28.avifAndJpegXl",
        name: tl_later!("AVIF and JPEG XL Images"),
        line: tl_later!("Open AVIF and JPEG XL pictures, or place them in a document. JPEG XL export is lossless and keeps transparency."),
        pictures: pictures!("avif"),
        shows: Shows::MenuRow("file.open"),
        when: When::Avif,
        ..FEATURE
    },
    Feature {
        // Pull requests: #15013.
        id: "0.28.avifAndJpegXl",
        name: tl_later!("JPEG XL Images"),
        line: tl_later!("Open JPEG XL pictures, or place them in a document. JPEG XL export is lossless and keeps transparency."),
        pictures: pictures!("jpeg-xl"),
        shows: Shows::MenuRow("file.open"),
        when: When::NoAvif,
        ..FEATURE
    },
];
