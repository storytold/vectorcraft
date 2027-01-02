//! The palette's results for the settings inside windows: one per setting that the tables here and the row builders of
//! Preferences and the effect dialogs name, shown as "Label, in Window". Its pick runs the command that opens that
//! window. A pick of a Preferences check box that always acts turns it on or off instead, and its row shows its state;
//! a pick of any other Preferences row opens the page at it ([`crate::prefs_dialog::setting_command`]). A setting
//! without a row key of its own (a button that shares its row, or a setting of a page that draws itself) opens the
//! page. The palette lists them while Preferences › General › Search Commands Also Finds Settings Inside Panels and Dialogs is on, and
//! the settings of [`TOOL_PREFERENCES`] while it is off too.
//!
//! The results do not follow the selection, as the palette's other results do not: a window that shows a setting only
//! for some selections, such as Repeat Options' Grid Type for a grid repeat, has a result for it at any time.
//! So has a panel whose Hide Options leaves the setting out: Show Options in the panel's menu brings it back.
//!
//! The palette lists a command once, so a window takes one row of a search: its own result or the setting that matches
//! the query best. The rows of Preferences have commands of their own, so a search lists each that matches. A setting
//! that is also an option of a panel ([`super::panel_options`]) has the option's row, whose pick changes it.

use std::collections::{HashMap, HashSet};

use craft::cms::convert::CmykConverter;
use craft::color_ui::{CmykModel, GrayModel};
use craft::keymap::CommandRef;
use craft::theme::{ColorModel, HsbModel, LabModel, RgbModel};
use craft::ui::menu::HelpEntry;
use vectorcraft_engine::cmd::prefscmds::spec;

use super::{full_name, last_segment, own_label, without_ellipsis};
use crate::VectorcraftApp;
use crate::dialogs::revolve::Place;
use crate::dialogs::three_d::setting_names;
use crate::i18n::{Lang, LangExt as _, fmt, in_language, tr, tr_id};

/// A setting's name in English and in the interface language.
type Name = (String, String);

/// The place of these results among results that match a query equally well: after every command ([`super::tie_order`]),
/// the settings of Preferences pages and panels first, then those of dialogs, then those of effects.
pub(super) const PANEL_ORDER: u8 = 6;
const DIALOG_ORDER: u8 = 7;
const EFFECT_ORDER: u8 = 8;

/// The labels of each panel's settings, as the panel writes them: (panel id, labels).
const PANELS: &[(&str, &[&str])] = &[
    ("stroke", &["Weight", "Start arrowhead", "End arrowhead", "Scale", "Align", "Profile", "Flip Along", "Flip Across"]),
    (
        "gradient",
        &[
            "Type:",
            "Draw:",
            "Stroke:",
            "Angle",
            "Aspect Ratio",
            "Direction",
            "Distance",
            "Method:",
            "Midpoints:",
            "Spread:",
            "Repeats",
            "Dither",
            "Opacity:",
            "Location:",
            "Presets:",
        ],
    ),
    ("transparency", &["Blend Mode", "Opacity", "Clip", "Invert Mask", "Isolate Blending", "Knockout Group", "Opacity & Mask Define Knockout Shape"]),
    (
        "transform",
        &[
            "Rotate",
            "Shear",
            "Vertical Shear",
            "Corner",
            "Corner Radius",
            "Scale Corners",
            "Scale Strokes & Effects",
            "Align to Pixel Grid",
            "Angle",
            "Pie Start Angle",
            "Pie End Angle",
            "Constrain Pie Angle",
            "Invert Pie",
            "Sides",
            "Points",
            "Ratio",
            "Radius",
            "Side Length",
            "Line Length",
            "Line Angle",
            "Measure Type by Glyph Bounds",
            "Align New Objects to Pixel Grid",
            "Use Registration Point for Symbol",
        ],
    ),
    ("align", &["Align To:", "Distribute Spacing:", "Use Preview Bounds", "Align to Glyph Bounds"]),
    ("magicWand", &["Tolerance:", "Fill Color", "Stroke Color", "Stroke Weight", "Opacity", "Blending Mode"]),
    ("attributes", &["Overprint Fill", "Overprint Stroke", "Show Center", "Reverse Path Direction", "Fill Rule", "Image Map:", "URL:", "Note:"]),
    (
        "patternOptions",
        &[
            "Tile Type:",
            "Brick Offset:",
            "Width:",
            "Height:",
            "Constrain Width and Height Proportions",
            "Size Tile to Art",
            "Move Tile with Art",
            "H Spacing:",
            "V Spacing:",
            "Overlap:",
            "Copies:",
            "Dim Copies to:",
            "Show Tile Edge",
            "Show Swatch Bounds",
        ],
    ),
    (
        "imageTrace",
        &[
            "Preset",
            "Enhanced",
            "View",
            "Divider",
            "Mode:",
            "Palette:",
            "Library:",
            "Colors:",
            "Grays",
            "Threshold",
            "Paths",
            "Corners",
            "Noise",
            "Method:",
            "Fills",
            "Strokes",
            "Stroke",
            "Snap Curves To Lines",
            "Shapes",
            "Auto Grouping",
            "Gradients",
            "Ignore Color",
            "Preview",
        ],
    ),
    ("blend", &["Spacing:", "Distance:", "Steps:", "Orientation:", "Direction:", "Type:", "Ramp:", "Shift:", "Create Spine:"]),
    (
        "mockup",
        &[
            "Bend Down:",
            "Bend Across:",
            "Relief:",
            "Top Left X:",
            "Top Left Y:",
            "Top Right X:",
            "Top Right Y:",
            "Bottom Right X:",
            "Bottom Right Y:",
            "Bottom Left X:",
            "Bottom Left Y:",
            "Horizontal:",
            "Vertical:",
            "Width:",
            "Height:",
            "Rotation:",
        ],
    ),
    (
        "repeater",
        &[
            "Mode:",
            "Shape:",
            "Side Shape:",
            "Shift:",
            "Spacing:",
            "Gap:",
            "Amplitude:",
            "Frequency:",
            "Copy Scale:",
            "Fixed Count (0 = Auto):",
            "Fixed Stripes (0 = Auto):",
            "Fixed Segments (0 = Auto):",
            "Rotate by Path",
            "Scaled Path",
            "Proportional Scaling",
            "Fixed Segment Gap",
            "Inner Radius:",
            "Ring Shift:",
            "Inner Turns:",
            "Decay:",
            "Bending:",
            "Spinning:",
            "Corner:",
            "Twirl:",
            "Stretch:",
            "Density:",
            "Fixed Rings (0 = Auto):",
            "Sides:",
            "Arms:",
            "Insert at Center",
            "Clockwise",
            "Reversed",
            "Absolute Spacing",
            "Count:",
            "Random Seed:",
            "Base X:",
            "Base Y:",
            "Minimum Separation:",
            "Radius (0 = Auto):",
            "Ring Spacing:",
            "Rings (0 = Auto):",
            "Minimum Tile Size:",
            "Maximum Tile Size:",
            "Tolerance:",
            "Sample Colors",
            "Geometry:",
            "Extent W:",
            "Extent H:",
            "Constrain Width and Height Proportions",
            "Space X:",
            "Space Y:",
            "Shift X:",
            "Shift Y:",
            "Content:",
            "Fixed Tile Count",
            "Vertical First",
            "Resize Changes Copy Count",
            "Flip:",
            "Rotation:",
            "Clipped Content",
            "Colorizer:",
            "Scaling:",
            "Minimum Scale:",
            "Maximum Scale:",
            "Rotate by Tone",
            "Tone Rotation:",
        ],
    ),
    (
        "character",
        &[
            "Style",
            "Character Alignment",
            "Kashidas",
            "Character Direction",
            "Fractional Widths",
            "No Break",
            "Snap to Glyph",
            "Baseline",
            "x-height",
            "Glyph Bounds",
            "Proximity Guides",
            "Angular Guides",
            "Anchor Point",
        ],
    ),
    (
        "openType",
        &[
            "Figure:",
            "Position:",
            "Standard Ligatures",
            "Contextual Alternates",
            "Discretionary Ligatures",
            "Swash",
            "Stylistic Alternates",
            "Titling Alternates",
            "Small Caps",
            "Ordinals",
            "Fractions",
            "Proportional Metrics",
            "H or V Style",
            "Roman Italics",
        ],
    ),
    (
        "paragraph",
        &[
            "Insert Kashidas",
            "Mojikumi Set",
            "Before Latin Text",
            "After Latin Text",
            "Kinsoku Set",
            "Kinsoku Shori Type",
            "Roman Hanging Punctuation",
            "Kurikaeshi Moji Shori",
            "Bunri-Kinshi",
            "Korean Line Break Anywhere",
        ],
    ),
    ("tabs", &["X:", "Y:", "Leader:", "Align On:"]),
    ("assetExport", &["Use Artboard Size", "Scale", "Suffix", "Format:"]),
    (
        "colorWheel",
        &[
            "Hue",
            "Saturation",
            "Lightness",
            "Chroma",
            "Opacity",
            "Hex or CSS color",
            "Show Out-of-Gamut Colors",
            "Show Harmony",
            "Show Opacity",
            "Show Hex Field",
            "Show Contrast",
            "Show Color Vision Preview",
            "Show Document Colors",
            "Harmony Rule",
            "Box Channel",
            "Copy Color As",
        ],
    ),
    ("colorThemes", &["Color Mode:", "Rule:", "Color", "Name:"]),
    ("cssProperties", &["Absolute Position", "Width and Height", "Unnamed Objects", "Rasterize Unsupported Art"]),
    (
        "flattenerPreview",
        &[
            "Highlight",
            "Overprints:",
            "Preset:",
            "Raster/Vector Balance:",
            "Line Art and Text Resolution:",
            "Gradient and Mesh Resolution:",
            "Convert All Text to Outlines",
            "Convert All Strokes to Outlines",
            "Clip Complex Regions",
            "Anti-alias Rasters",
            "Preserve Alpha Transparency",
            "Preserve Overprints and Spot Colors",
        ],
    ),
    ("libraries", &["Library", "View"]),
    ("navigator", &["View Artboard Contents Only"]),
    ("preflight", &["Output:", "Minimum PPI:", "Use Print Artboard Settings", "Active Artboard Only"]),
    (
        "properties",
        &[
            "Units",
            "Snap to Point",
            "Snap to Grid",
            "Keyboard Increment",
            "Scale Strokes & Effects",
            "Scale Corners",
            "Segment Angle",
            "Corner",
            "Corner Radius",
            "Opacity",
            "Profile",
            "Appearance",
            "Size",
            "All Artboards",
            "Range:",
            "Include Objects On Canvas",
            "Intensity",
            "Twirl Rate",
            "Complexity",
            "Diameter",
            "Symbol Set Density:",
            "Preset",
            "Pivot",
            "Rotate",
            "Dynamic Text",
            "Word Gap",
            "Line Gap",
            "Name:",
            "Fill:",
        ],
    ),
    // The rows of Color Settings are in [`DIALOGS`] under the command that scrolls to them.
    (
        "separations",
        &[
            "Overprint Preview (separations)",
            "Show Single Plates in Black",
            "Assign:",
            "Profile:",
            "Proof Setup",
            "Proof Colors",
            "Simulate Paper",
            "Overprint Preview",
        ],
    ),
    ("svgInteractivity", &["Event:", "JavaScript:"]),
    ("symbols", &["Replace:"]),
    // The panel shows a 3D effect's own rows too; [`entries`] adds them.
    (
        "threeD",
        &[
            "Object type",
            "Base Color",
            "Opacity",
            "Roughness",
            "Metallic",
            "Tile Horizontally",
            "Tile Vertically",
            "Horizontal Offset",
            "Vertical Offset",
            "Height Strength",
            "Trace Strokes as Single Lines",
        ],
    ),
];

/// The fields of the shared transform editor, which the Transform and Properties panels show.
const TRANSFORM_FIELDS: &[(&str, &str)] = &[
    ("transform.referencePointName", "Reference point"),
    ("transform.xName", "X position"),
    ("transform.yName", "Y position"),
    ("transform.wName", "Width"),
    ("transform.hName", "Height"),
    ("transform.link", "Maintain aspect ratio"),
];

/// The settings the framework's shared editors draw in a panel or a dialog: (the window's result, (word id, English) of
/// each label). The catalogs name these by their word ids.
const SHARED: &[(&str, &[(&str, &str)])] = &[
    (
        "panel:stroke",
        &[
            ("strokeEditor.caps", "Caps"),
            ("strokeEditor.corners", "Corners"),
            ("strokeEditor.miterLimit", "Miter limit"),
            ("strokeEditor.alignment", "Alignment"),
            ("strokeEditor.dashedLine", "Dashed line"),
            ("strokeEditor.dash", "Dash"),
            ("strokeEditor.gap", "Gap"),
            ("strokeEditor.dashOffset", "Dash offset"),
            ("strokeEditor.dashAlign", "Align dashes"),
        ],
    ),
    (
        "panel:character",
        &[
            ("character.family", "Font family"),
            ("character.size", "Font size"),
            ("character.leading", "Leading"),
            ("character.kerning", "Kerning"),
            ("character.tracking", "Tracking"),
            ("character.verticalScale", "Vertical scale"),
            ("character.horizontalScale", "Horizontal scale"),
            ("character.baselineShift", "Baseline shift"),
            ("character.rotation", "Rotation"),
            ("character.language", "Language"),
            ("character.antiAlias", "Anti-aliasing"),
            ("character.fontHeight", "Set Font Height Reference"),
            ("character.akiLeft", "Insert Aki Left"),
            ("character.akiRight", "Insert Aki Right"),
            ("character.tsume", "Tsume"),
            ("character.diacriticX", "Horizontal Diacritic Position"),
            ("character.diacriticY", "Vertical Diacritic Position"),
        ],
    ),
    // The panel shows its channel sliders too; [`entries`] adds them.
    ("panel:color", &[("colorPanel.hexColor", "Hex color"), ("colorPanel.tint", "Tint")]),
    ("panel:navigator", &[("navigator.zoom", "Zoom")]),
    (
        "panel:paragraph",
        &[
            ("paragraph.alignment", "Alignment"),
            ("paragraph.direction", "Direction"),
            ("paragraph.startIndent", "Indent left margin"),
            ("paragraph.endIndent", "Indent right margin"),
            ("paragraph.firstLineIndent", "Indent first line"),
            ("paragraph.spaceBefore", "Add space before paragraph"),
            ("paragraph.spaceAfter", "Add space after paragraph"),
            ("paragraph.hyphenate", "Hyphenate"),
        ],
    ),
    ("panel:transform", TRANSFORM_FIELDS),
    ("panel:properties", TRANSFORM_FIELDS),
    ("file.print", &[("printDialog.preset", "Print Preset")]),
    (
        "edit.findReplace",
        &[("find.replaceWith", "Replace with:"), ("find.matchCase", "Match case"), ("find.findWholeWordsOnly", "Find whole words only")],
    ),
    ("ui.checkSpelling", &[("checkSpelling.changeTo", "Change To:"), ("checkSpelling.allLayers", "Check All Layers")]),
    (
        "file.saveForWeb",
        &[
            ("saveForWeb.preset", "Preset"),
            ("saveForWeb.format", "Format"),
            ("saveForWeb.colorTable", "Color Table"),
            ("saveForWeb.colors", "Colors"),
            ("saveForWeb.dither", "Dither"),
            ("saveForWeb.amount", "Amount"),
            ("saveForWeb.transparency", "Transparency"),
            ("saveForWeb.transparencyDither", "Transparency Dither"),
            ("saveForWeb.transparencyAmount", "Transparency Amount"),
            ("saveForWeb.interlaced", "Interlaced"),
            ("saveForWeb.webSnap", "Web Snap"),
            ("saveForWeb.lossy", "Lossy"),
            ("saveForWeb.quality", "Quality"),
            ("saveForWeb.progressive", "Progressive"),
            ("saveForWeb.optimizedBox", "Optimized"),
            ("saveForWeb.lossless", "Lossless"),
            ("saveForWeb.embedProfile", "Embed Color Profile"),
            ("saveForWeb.matte", "Matte"),
            ("saveForWeb.convertSrgb", "Convert to sRGB"),
            ("saveForWeb.metadata", "Metadata"),
            ("saveForWeb.width", "Width"),
            ("saveForWeb.height", "Height"),
            ("saveForWeb.constrainProportions", "Constrain proportions"),
            ("saveForWeb.percent", "Percent"),
            ("saveForWeb.antiAlias", "Anti-aliasing"),
            ("saveForWeb.clipToArtboard", "Clip to Artboard"),
            ("saveForWeb.artboard", "Artboard"),
            ("saveForWeb.output", "Output"),
            ("saveForWeb.slices", "Slices"),
            ("saveForWeb.downloadSpeed", "Download"),
        ],
    ),
    (
        "file.export.pdf",
        &[
            ("pdfExportDialog.preset", "Preset"),
            ("pdfExportDialog.standard", "Standard"),
            ("pdfExportDialog.compatibility", "Compatibility"),
            ("pdfExportDialog.preserveEditing", "Preserve editing capabilities"),
            ("pdfExportDialog.thumbnails", "Embed page thumbnails"),
            ("pdfExportDialog.fastWebView", "Optimize for fast web view"),
            ("pdfExportDialog.viewAfterSaving", "View PDF after saving"),
            ("pdfExportDialog.createLayers", "Create PDF layers from layers and sublayers"),
            ("pdfExportDialog.includeNonPrinting", "Include non-printing layers"),
            ("pdfExportDialog.longPages", "Write long pages in points"),
            ("pdfExportDialog.artboards", "Artboards"),
            ("pdfExportDialog.range", "Range"),
            ("pdfExportDialog.colorImages", "Color images"),
            ("pdfExportDialog.grayImages", "Grayscale images"),
            ("pdfExportDialog.monoImages", "Monochrome images"),
            ("pdfExportDialog.downsampling", "Downsampling"),
            ("pdfExportDialog.compression", "Compression"),
            ("pdfExportDialog.quality", "Quality"),
            ("pdfExportDialog.compressText", "Compress text and line art"),
            ("pdfExportDialog.allMarks", "All printer's marks"),
            ("pdfExportDialog.trimMarks", "Trim marks"),
            ("pdfExportDialog.registrationMarks", "Registration marks"),
            ("pdfExportDialog.colorBars", "Color bars"),
            ("pdfExportDialog.pageInformation", "Page information"),
            ("pdfExportDialog.markType", "Printer mark type"),
            ("pdfExportDialog.markWeight", "Trim mark weight"),
            ("pdfExportDialog.markOffset", "Offset"),
            ("pdfExportDialog.bleeds", "Bleeds"),
            ("pdfExportDialog.useDocumentBleed", "Use document bleed settings"),
            ("pdfExportDialog.colorConversion", "Color conversion"),
            ("pdfExportDialog.destination", "Destination"),
            ("pdfExportDialog.profileInclusion", "Profile inclusion"),
            ("pdfExportDialog.intentProfile", "Output intent profile"),
            ("pdfExportDialog.outputCondition", "Output condition"),
            ("pdfExportDialog.conditionIdentifier", "Condition identifier"),
            ("pdfExportDialog.registryName", "Registry name"),
            ("pdfExportDialog.trapped", "Mark as trapped"),
            ("pdfExportDialog.subsetBelow", "Subset fonts below"),
            ("pdfExportDialog.outlineText", "Convert text to outlines"),
            ("pdfExportDialog.overprint", "Overprint"),
            ("pdfExportDialog.flattenerPreset", "Flattener preset"),
            ("pdfExportDialog.requireOpenPassword", "Require a password to open the document"),
            ("pdfExportDialog.openPassword", "Open password"),
            ("pdfExportDialog.restrictPermissions", "Restrict printing, editing and other tasks"),
            ("pdfExportDialog.permissionsPassword", "Permissions password"),
            ("pdfExportDialog.printingAllowed", "Printing allowed"),
            ("pdfExportDialog.changesAllowed", "Changes allowed"),
            ("pdfExportDialog.allowCopy", "Enable copying of text, images and other content"),
            ("pdfExportDialog.allowReader", "Enable text access for screen readers"),
            ("pdfExportDialog.plaintextMetadata", "Enable plaintext metadata"),
        ],
    ),
];

/// A dialog and the labels of its settings, as the dialog writes them.
struct Dialog {
    /// The result whose pick opens the dialog.
    command: &'static str,
    /// The dialog's heading, where the result's own name does not say which dialog it is ("Options…").
    title: Option<&'static str>,
    labels: &'static [&'static str],
    /// The settings whose label needs the heading above it: (heading, labels). Their results show both ("Missing
    /// Profiles: Ask When Opening").
    groups: &'static [(&'static str, &'static [&'static str])],
}

impl Dialog {
    const fn grouped(self, groups: &'static [(&'static str, &'static [&'static str])]) -> Dialog {
        Dialog { groups, ..self }
    }
}

const fn dialog(command: &'static str, labels: &'static [&'static str]) -> Dialog {
    Dialog { command, title: None, labels, groups: &[] }
}

const fn titled(command: &'static str, title: &'static str, labels: &'static [&'static str]) -> Dialog {
    Dialog { command, title: Some(title), labels, groups: &[] }
}

/// The dialogs that write their labels themselves. Generic parameter dialogs use [`PARAMETERS`] and the menu items' own
/// values, and effects use their rows.
const DIALOGS: &[Dialog] = &[
    dialog(
        "file.documentSetup",
        &[
            "Units:",
            "Bleed:",
            "Canvas:",
            "Show Images in Outline Mode",
            "Highlight Substituted Glyphs",
            "Don't Fill Open Paths",
            "Grid Size:",
            "Grid Colors:",
            "Simulate Colored Paper",
            "Discard White Overprint in Output",
            "Language:",
            "Double Quotes:",
            "Single Quotes:",
            "Use Typographer's Quotes",
            "Superscript Size:",
            "Superscript Position:",
            "Subscript Size:",
            "Subscript Position:",
            "Small Caps:",
            "Export:",
            "Preset:",
            "Color Mode:",
        ],
    )
    .grouped(&[("Bleed:", &["Top", "Bottom", "Left", "Right"]), ("Assign Profile", &["RGB:", "CMYK:"])]),
    titled(
        "file.newDialog",
        tl_later!("New Document"),
        &[
            "Width",
            "Height",
            "Orientation",
            "Artboards",
            "Units",
            "Bleed",
            "Color Mode",
            "Raster Effects",
            "Preview Mode",
            "Background Contents",
            "Canvas",
            "Artboard Layout",
            "Spacing",
            "Columns",
            "Align New Objects to Pixel Grid",
        ],
    )
    .grouped(&[("Bleed", &["Top", "Bottom", "Left", "Right"])]),
    dialog(
        "ui.newArtboard",
        &[
            "Name:",
            "Width:",
            "Height:",
            "Reference Point:",
            "X:",
            "Y:",
            "Show Center Mark",
            "Show Cross Hairs",
            "Show Video Safe Areas",
            "Video Ruler Pixel Aspect Ratio:",
            "Fade Region Outside Artboard",
            "Update While Dragging",
            "Convert to Artboards Offset:",
            "Background Color:",
            "Guide Label:",
        ],
    ),
    dialog(
        "file.print",
        &[
            "Copies:",
            "Collate",
            "Reverse Order",
            "Artboards",
            "Range:",
            "Skip Blank Artboards",
            "Ignore Artboards (all the art as one page)",
            "Send PDF directly (bypass driver)",
            "PPD:",
            "Size:",
            "Width:",
            "Height:",
            "Auto-Rotate (turn the paper to each artboard)",
            "Orientation:",
            "Transverse (the page a quarter turn on the paper)",
            "Print Layers:",
            "Placement:",
            "Scaling:",
            "Scale:",
            "Overlap:",
            "Tile Range:",
            "Copies per Sheet (as many as fit, in a grid)",
            "Gutter:",
            "Mode:",
            "Emulsion:",
            "Image:",
            "Convert All Spot Colors to Process",
            "Overprint Black",
            "Trim Marks",
            "Registration Marks",
            "Color Bars",
            "Page Information",
            "Printer's Marks Type:",
            "Trim Mark Weight:",
            "Offset:",
            "Use document bleed settings",
            "Language level:",
            "Data Format:",
            "Automatic flatness",
            "Flatness:",
            "Download:",
            "Printer profile:",
            "Rendering intent:",
            "Preserve CMYK Numbers",
            "Unprintable margin:",
            "Print as Bitmap",
            "Resolution:",
            "Overprints:",
            "Preset:",
        ],
    )
    .grouped(&[("Bleeds", &["Top:", "Bottom:", "Left:", "Right:"])]),
    dialog(
        "file.exportForScreens",
        &[
            "Scale",
            "Suffix",
            "Format",
            "Prefix:",
            "Filename Pattern",
            "Select:",
            "Range:",
            "Preset:",
            "Export to:",
            "Include Bleed",
            "Include Artboard Fill",
            "Export to the Document's Folder",
            "Open Location after Export",
            "Create Sub-folders",
            "Folders:",
            "Export PDFs As:",
            "Export Preset:",
            "Start at:",
            "More Options",
        ],
    ),
    dialog("document.exportForOffice", &["Resolution:", "Artboard:", "Transparent Background"]),
    dialog(
        "file.info",
        &[
            "Document Title:",
            "Author:",
            "Author Title:",
            "Description:",
            "Rating:",
            "Keywords:",
            "Copyright Status:",
            "Copyright Notice:",
            "Copyright Info URL:",
        ],
    ),
    dialog(
        "ui.cutDialog",
        &[
            "Machine:",
            "Language:",
            "Tool:",
            "Tool Condition:",
            "Speed (cm/s):",
            "Speed:",
            "Force:",
            "Acceleration:",
            "Blade Offset (mm):",
            "Blade Depth:",
            "Passes:",
            "Overcut (mm):",
            "Place By:",
            "X (mm):",
            "Y (mm):",
            "Scale (%):",
            "Rotation:",
            "Mirror Horizontally",
            "Mirror Vertically",
            "Copies:",
            "Copies per Row:",
            "Spacing (mm):",
            "Media Width (mm):",
            "Media Length (mm):",
            "Connection:",
            "Cutter:",
            "Serial Port:",
            "Speed (bits per second):",
            "Address:",
            "File or Device:",
            "Blade Offset:",
            "Force (g):",
            "Vector Quality:",
            "Smoothing:",
            "Auto Unroll:",
        ],
    ),
    dialog(
        "ui.labelPrintDialog",
        &[
            "Printer:",
            "Connection:",
            "Address:",
            "Serial Port:",
            "Speed (bits per second):",
            "Flow Control:",
            "Language:",
            "Resolution (dpi):",
            "Darkness:",
            "Width (mm):",
            "Length (mm):",
            "Labels:",
            "Gap (mm):",
            "Copies:",
            "Print:",
            "Artboard:",
            "Size:",
            "Rotation:",
            "Dither:",
            "Threshold:",
        ],
    ),
    titled(
        "document.rasterEffectsSettings",
        "Document Raster Effects Settings",
        &["Resolution:", "Color Model:", "Background:", "Anti-alias", "Create Clipping Mask", "Add Around Object", "Preserve Spot Colors"],
    ),
    titled(
        "ui.proofSetupDialog",
        "Proof Setup",
        &["Device to Simulate:", "Preserve CMYK Numbers", "Preserve RGB Numbers", "Rendering intent:", "Simulate Paper Color", "Simulate Black Ink"],
    ),
    dialog(
        "object.move",
        &["Horizontal", "Vertical", "Distance", "Angle", "Transform Objects", "Transform Patterns", "Copy (make a transformed copy)"],
    ),
    dialog("object.rotate", &["Angle", "Transform Objects", "Transform Patterns", "Copy (make a transformed copy)"]),
    dialog(
        "object.scale",
        &["Uniform", "Scale Corners", "Scale Strokes & Effects", "Transform Objects", "Transform Patterns", "Copy (make a transformed copy)"],
    ),
    dialog("object.reflect", &["Angle", "Transform Objects", "Transform Patterns", "Copy (make a transformed copy)"]),
    dialog("object.shear", &["Axis Angle", "Transform Objects", "Transform Patterns", "Copy (make a transformed copy)"]),
    dialog(
        "object.transformEach",
        &[
            "Constrain Width and Height Proportions",
            "Scale mode",
            "Reference Point",
            "Reflect X",
            "Reflect Y",
            "Random",
            "Scale Corners",
            "Scale Strokes & Effects",
            "Transform Objects",
            "Transform Patterns",
        ],
    ),
    dialog(
        "object.stepAndRepeat",
        &[
            "Rows",
            "Columns",
            "Horizontal Gap",
            "Vertical Gap",
            "Cut Path",
            "Measure Gaps Between",
            "Cut Layer",
            "Cut Stroke Swatch",
            "Fill the Artboard",
            "Margin",
            "Rotate 180°",
            "Bridges",
            "Bridge Count",
            "Maximum Bridge Spacing",
            "Bridge Width",
            "Bridge Placement",
        ],
    ),
    dialog(
        "guide.grid",
        &[
            "Place On",
            "Guides Cross",
            "Make Columns",
            "Columns",
            "Column Width",
            "Align Columns",
            "Make Rows",
            "Rows",
            "Row Height",
            "Align Rows",
            "Set Gutters In",
            "Column Gutter",
            "Row Gutter",
            "Units Across and Down",
            "Units per Gutter",
            "Top Margin",
            "Bottom Margin",
            "Left Margin",
            "Right Margin",
            "Replace Existing Guides",
        ],
    ),
    dialog("object.path.splitIntoGrid", &["Rows:", "Columns:", "Height:", "Width:", "Gutter:", "Total:", "Add Guides"]),
    titled("object.blend.options", "Blend Options", &["Spacing:", "Steps", "Distance", "Orientation:"]),
    titled(
        "object.envelope.options",
        "Envelope Options",
        &["Anti-Alias", "Preserve Shape Using:", "Fidelity:", "Distort Appearance", "Distort Linear Gradients", "Distort Pattern Fills"],
    ),
    titled("object.envelope.makeWithWarp", "Warp Options", &["Style:", "Bend:", "Horizontal:", "Vertical:"]),
    titled("object.envelope.makeWithMesh", "Envelope Mesh", &["Rows:", "Columns:"]),
    dialog("ui.expandDialog", &["Object", "Fill", "Stroke", "Objects"]),
    // The command scrolls the Separations Preview panel to its Color Settings section.
    dialog("edit.colorSettings", &["RGB:", "CMYK:", "Intent:", "Use Black Point Compensation", "RGB Policy:", "CMYK Policy:"])
        .grouped(&[("Profile Mismatches:", &["Ask When Opening", "Ask When Pasting"]), ("Missing Profiles:", &["Ask When Opening"])]),
    titled(
        "file.export.svg",
        "SVG Options",
        &[
            "SVG Profile:",
            "Styling:",
            "Font:",
            "Images:",
            "Object IDs:",
            "Decimal:",
            "Encoding:",
            "Units:",
            "Minify",
            "Responsive",
            "Embed Fonts (Glyphs Used)",
            "Fewer <tspan> Elements",
            "Include Metadata",
            "Include Variable Data",
            "Use Artboards",
            "Artboards:",
            "Range:",
            "Show Code",
        ],
    ),
    dialog(
        "ui.packageDialog",
        &[
            "Location",
            "Folder Name",
            "Copy Links",
            "Collect Links in a Separate Folder",
            "Relink Linked Files to the Document",
            "Copy Fonts Used in the Document",
            "Create Report",
        ],
    ),
    dialog(
        "ui.flattenTransparencyDialog",
        &[
            "Raster/Vector Balance:",
            "Line Art and Text Resolution:",
            "Gradient and Mesh Resolution:",
            "Convert All Text to Outlines",
            "Convert All Strokes to Outlines",
            "Clip Complex Regions",
            "Anti-alias Rasters",
            "Preserve Alpha Transparency",
            "Preserve Overprints and Spot Colors",
        ],
    ),
    dialog("object.pathfinder.options", &["Precision:", "Remove Redundant Points", "Divide and Outline Will Remove Unpainted Artwork"]),
    dialog(
        "object.createObjectMosaic",
        &["Constrain Width and Height Proportions", "Constrain Ratio:", "Result:", "Resize Using Percentages", "Delete Raster"],
    )
    .grouped(&[("New Size:", &["Width:", "Height:"]), ("Tile Spacing:", &["Width:", "Height:"]), ("Number of Tiles:", &["Width:", "Height:"])]),
    dialog(
        "object.vectorHalftone",
        &[
            "Style",
            "Shape",
            "Frequency",
            "Angle",
            "Screens",
            "Show Cyan",
            "Cyan Angle",
            "Show Magenta",
            "Magenta Angle",
            "Show Yellow",
            "Yellow Angle",
            "Show Black",
            "Black Angle",
            "Color",
            "Dot Color from Art",
            "Invert",
            "Clip to Art",
            "Screening",
            "Minimum Dot",
            "Spread",
            "Seed",
            "Keep Original",
        ],
    ),
    titled("ui.livePaintGapOptions", "Gap Options", &["Gap Detection", "Paint Stops At", "Custom", "Gap Preview Color", "Close Gaps With Paths"]),
    dialog("artboard.rearrange", &["Layout:", "Layout Order:", "Rows:", "Columns:", "Spacing:", "Move Artwork with Artboard"]),
    titled(
        "graph.setType",
        "Graph Type",
        &[
            "Type",
            "Value Axis",
            "Separate Scales",
            "Add Drop Shadow",
            "First Row in Front",
            "Add Legend Across Top",
            "First Column in Front",
            "Legend",
            "Column Width",
            "Bar Width",
            "Cluster Width",
            "Mark Data Points",
            "Edge-to-Edge Lines",
            "Connect Data Points",
            "Draw Filled Lines",
            "Line Width",
            "Position",
            "Sort",
            "Override Calculated Values",
            "Minimum",
            "Maximum",
            "Divisions",
            "Length",
            "Tick Marks per Division",
            "Draw Tick Marks Between Labels",
            "Prefix",
            "Suffix",
        ],
    ),
    titled("graph.setData", "Graph Data", &["Number of Decimals:", "Column Width:"]),
    titled("graph.column", "Graph Column", &["Column Type:", "Each Design Represents:", "For Fractions:"]),
    dialog(
        "ui.bulletsAndNumbering",
        &["Level:", "Bullet Character:", "Number Style:", "Start at:", "Alignment:", "Left Indent:", "First Line Indent:"],
    ),
    dialog("ui.justification", &["Word Spacing", "Letter Spacing", "Glyph Scaling", "Auto Leading:", "Single Word Justification:"]),
    dialog(
        "ui.hyphenation",
        &["Words Longer Than:", "After First:", "Before Last:", "Hyphen Limit:", "Hyphenation Zone:", "Hyphenate Capitalized Words"],
    ),
    dialog("ui.warichuSettings", &["Lines:", "Line Gap:", "Scale:", "Alignment:", "Characters Before Break:", "Characters After Break:"]),
    dialog("ui.tateChuYokoSettings", &["Up/Down:", "Left/Right:"]),
    dialog(
        "type.smartPunctuation",
        &["Smart Quotes", "Smart Spaces", "En, Em Dashes", "Ellipses", "Expert Fractions", "Replace In", "Report Results"],
    ),
    dialog("edit.findReplace", &["Search Backwards", "Check Hidden Layers", "Check Locked Layers"]),
    dialog("ui.corners", &["Corner:", "Radius:"]),
    dialog(
        "ui.colorBalanceDialog",
        &["Color Mode", "Convert", "Red", "Green", "Blue", "Cyan", "Magenta", "Yellow", "Black", "Tint", "Fill", "Stroke"],
    ),
    dialog("ui.saturateDialog", &["Intensity"]),
    dialog("ui.indexedColorDialog", &["Reduction", "Colors", "Dither", "Amount"]),
    dialog("ui.newColorGroup", &["Name:", "Create From:", "Convert Process to Global", "Include Swatches for Tints"]),
    dialog(
        "ui.recolorDialog",
        &["Preset:", "Colors:", "Method:", "Color Mode:", "Tint", "Harmony Rules", "Limit to Library:", "Temperature", "Luminosity"],
    )
    .grouped(&[("Preserve:", &["White", "Black", "Grays"])]),
    dialog("ui.spotColors", &["Lab Spot Colors:"]),
    dialog(
        "ui.symbolOptions",
        &["Name:", "Export Type:", "Symbol Type:", "Registration:", "Enable Guides for 9-Slice Scaling", "Align to Pixel Grid"],
    ),
    titled("ui.layerOptions", "Layer Options", &["Name:", "Color:", "Template", "Show", "Preview", "Lock", "Print", "Dim Images to:"]),
    titled("ui.layersPanelOptions", "Layers Panel Options", &["Row Size:", "Other row height", "Show Layers Only", "Locate Selected Objects"])
        .grouped(&[("Thumbnails:", &["Layers", "Group", "Object"])]),
    titled("ui.navigatorPanelOptions", "Navigator Panel Options", &["Color:", "Draw Dashed Lines as Solid Lines"]),
    titled("ui.attributesPanelOptions", "Attributes Panel Options", &["Number of Recent URLs:"]),
    dialog("ui.colorGuideOptions", &["Steps:", "Variation:"]),
    dialog("ui.graphicStyleOptions", &["Style Name:"]),
    dialog(
        "ui.perspectiveGridDialog",
        &[
            "Preset:",
            "Type:",
            "Units:",
            "Scale:",
            "Artboard:",
            "Real World:",
            "Gridline every:",
            "Viewing Angle:",
            "Viewing Distance:",
            "Horizon Height:",
            "Left Grid:",
            "Right Grid:",
            "Horizontal Grid:",
            "Opacity:",
        ],
    )
    .grouped(&[("Third Vanishing Point:", &["X:", "Y:"])]),
    dialog("ui.placementOptionsDialog", &["Preserve:", "Alignment:", "Clip to Bounding Box"]),
    dialog("file.place", &["Link", "Template", "Replace", "Show Import Options"]),
    dialog("file.exportAs", &["Format:", "Use Artboards", "Artboards", "Range:"]),
    dialog("file.export.png", &["Resolution:", "Background Color:", "Anti-aliasing:", "Interlaced"]),
    dialog(
        "ui.epsOptionsDialog",
        &[
            "Overprints:",
            "Preset:",
            "Embed Fonts (for other applications)",
            "Editable EPS",
            "Include Linked Files",
            "Include Document Thumbnails",
            "Include CMYK PostScript in RGB Files",
            "Compatible Gradient and Gradient Mesh Printing",
            "PostScript:",
        ],
    )
    .grouped(&[("Preview", &["Format:"])]),
    dialog(
        "ui.dxfOptionsDialog",
        &[
            "Preset:",
            "Version:",
            "Binary DXF",
            "Scale:",
            "Scale Lineweights",
            "Number of Colors:",
            "Raster File Format:",
            "Include Placed Images",
            "Export Selected Art Only",
            "Alter Paths for Appearance",
            "Outline Text",
            "Include Fill Hatches",
            "Always Export Group as Block Reference",
        ],
    ),
    dialog(
        "ui.hpglOptionsDialog",
        &["Version:", "Curve Tolerance:", "Origin:", "Pens:", "Pen color", "Draw the Nearest Path Next", "Draw Inner Paths First"],
    ),
    dialog("type.addSelectionAsCharacters", &["Characters in order", "Fit the glyph artboards"]),
    dialog("type.findFont", &["Replace With Font From", "Find In"]),
    dialog(
        "ui.newCharStyle",
        &[
            "Style Name:",
            "Font Family:",
            "Font Style:",
            "Size",
            "Leading",
            "Kerning",
            "Tracking",
            "Case",
            "Position",
            "Underline",
            "Strikethrough",
            "Standard Vertical Roman Alignment",
            "Character Alignment",
            "Horizontal Scale",
            "Vertical Scale",
            "Baseline Shift",
            "Tate-chu-yoko Up/Down",
            "Tate-chu-yoko Left/Right",
            "Character Rotation",
            "Insert Aki Left",
            "Insert Aki Right",
            "Tsume",
            "Adjust Horizontal Diacritic Position",
            "Adjust Vertical Diacritic Position",
            "Language:",
            "Fill",
            "Fill Tint",
            "Stroke",
            "Stroke Tint",
            "Weight",
            "Overprint Fill",
            "Overprint Stroke",
            "Figure:",
            "Standard Ligatures",
            "Contextual Alternates",
            "Discretionary Ligatures",
            "Swash",
            "Stylistic Alternates",
            "Titling Alternates",
            "Ordinals",
            "Fractions",
            "H or V Style",
            "Roman Italics",
            "Stylistic Sets",
        ],
    )
    .grouped(&[("OpenType Features", &["Position:"])]),
    dialog(
        "ui.newParaStyle",
        &[
            "Style Name:",
            "Alignment:",
            "Direction:",
            "Left Indent",
            "Right Indent",
            "First-line Left Indent",
            "Space Before Paragraph",
            "Space After Paragraph",
            "Leader:",
            "Align On:",
            "Composition",
            "Roman Hanging Punctuation",
            "Hyphenation",
            "Words Longer Than:",
            "After First:",
            "Before Last:",
            "Hyphen Limit:",
            "Hyphenation Zone:",
            "Hyphenate Capitalized Words",
            "Auto Leading:",
            "Single Word Justification:",
            "Bunri-Kinshi",
            "Korean Line Break Anywhere",
        ],
    )
    .grouped(&[
        ("Tabs", &["Alignment:"]),
        ("Word Spacing:", &["Minimum", "Desired", "Maximum"]),
        ("Letter Spacing:", &["Minimum", "Desired", "Maximum"]),
        ("Glyph Scaling:", &["Minimum", "Desired", "Maximum"]),
    ]),
    dialog("ui.newLayer", &["Name:", "Color:", "Template", "Show", "Preview", "Lock", "Print", "Dim Images to:"]),
    dialog("ui.colorGroupOptions", &["Name:"]),
    dialog("ui.tileEdgeColor", &["Color"]),
    dialog("ui.saveSwatchLibrary", &["Name:", "Format:", "Save To:", "Selected Swatches Only"]),
    dialog("ui.saveGraphicStyleLibrary", &["Name:", "Save To:", "Selected Styles Only"]),
    dialog("ui.saveSymbolLibrary", &["Name:", "Save To:", "Selected Symbols Only"]),
    dialog("ui.saveBrushLibrary", &["Name:", "Save To:", "Selected Brushes Only"]),
    dialog("ui.javascriptFilesDialog", &["File or URL:"]),
    dialog("ui.svgFilterDialog", &["Code"]),
    dialog("ui.relinkDialog", &["Replace:"]),
    titled("ui.findLinksInFolder", "Find Linked Files", &["Copy into the document's folder"]),
    dialog(
        "ui.batchDialog",
        &[
            "Play:",
            "Source Folder:",
            "Include All Subdirectories",
            "Destination:",
            "Destination Folder:",
            "File Name:",
            "Override Action \"Open\" Commands",
            "Override Action \"Save\" Commands",
            "Override Action \"Export\" Commands",
            "Stop on Errors",
            "Log Errors to File",
            "Error Log:",
        ],
    ),
    dialog("ui.perspectivePlane", &["Location:"]),
    dialog(
        "window.workspace.options",
        &[
            "General:",
            "Stroke:",
            "Type:",
            "Keyboard Increment:",
            "Shortcut Set:",
            "Smart Guides:",
            "Snap to Grid:",
            "Snap to Point:",
            "Snap to Pixel:",
            "Snap to Glyph:",
            "Show Grid:",
        ],
    ),
];

/// Generic dialogs with values supplied when a bare command opens them, given as (command, heading, parameters).
const PARAMETERS: &[(&str, &str, &[&str])] = &[
    ("view.rotate", "Rotate View", &["angle"]),
    ("view.saved.new", "New View", &["name"]),
    ("select.save", "Save Selection", &["name"]),
    (crate::addons::packaging::SET_FOLD_ANGLE, "Set Fold Angle", &["angle"]),
    (
        "text.areaOptions",
        "Area Type Options",
        &[
            "width",
            "height",
            "rows",
            "columns",
            "gutter",
            "rowGutter",
            "inset",
            "firstBaseline",
            "firstBaselineMin",
            "verticalAlign",
            "flow",
            "wordGap",
            "lineGap",
            "fit",
            "fitMinPercent",
        ],
    ),
    (crate::addons::image::COLOR_MASK, "Color Mask", &["background", "colors", "contiguous", "match", "tolerance", "softness"]),
    ("type.pathOptions", "Type on a Path Options", &["effect", "flip", "alignToPath", "spacing"]),
    ("object.textWrap.options", "Text Wrap Options", &["offset", "invert"]),
    (
        "object.repeat.options",
        "Repeat Options",
        &[
            "angle",
            "instances",
            "radius",
            "reverseOverlap",
            "startAngle",
            "endAngle",
            "hSpacing",
            "vSpacing",
            "rows",
            "cols",
            "gridType",
            "flipRows",
            "flipCols",
        ],
    ),
    ("object.rasterize", "Rasterize", &["ppi", "colorModel", "background", "antiAlias", "clippingMask", "addAround"]),
];

/// The fields that [`DIALOGS`] does not have because their dialogs name them by their keys.
const KEYED: &[(&str, &[&str])] = &[
    ("object.scale", &["sx", "sy"]),
    ("object.reflect", &["axis"]),
    ("object.shear", &["angle", "axis"]),
    ("object.path.offsetPath", &["offset", "joins", "miterLimit"]),
];

/// The labels of the tools' options, as their dialogs write them or, for the Width tool, as its Control bar switch is
/// named: (tool id, labels). Their results show the options as a double-click on the tool does ([`opening`]).
const TOOL_OPTIONS: &[(&str, &[&str])] = &[
    (vectorcraft_tools::addons::measure_inspect::ID, &["Curve Normal Divisions"]),
    ("arc", &["Ease Arc Ends Toward the Chord"]),
    ("ellipse", &["Keep Ellipses with Other Anchor Counts Live"]),
    ("paintbrush", &["Paintbrush Click Draws a Dot"]),
    ("width", &["Start Arrow"]),
];

/// The tools' options in the Control bar that are preferences and have no row in the Preferences window: (tool id, label
/// in [`TOOL_OPTIONS`], key). Each has a result while settings are not listed too ([`tool_preferences`]).
const TOOL_PREFERENCES: &[(&str, &str, &str)] = &[("width", "Start Arrow", "widthToolStartArrow")];

/// The names, in English and in `lang`, of the settings [`TOOL_OPTIONS`] gives the tool whose result is `id`.
pub(super) fn tool_option_names(id: &str, lang: Lang) -> impl Iterator<Item = String> {
    let tool = id.strip_prefix("tool:");
    let labels = TOOL_OPTIONS.iter().filter(move |(listed, _)| Some(*listed) == tool).flat_map(|(_, labels)| labels.iter());
    labels.flat_map(move |label| <[String; 2]>::from(in_both(lang, label)))
}

/// Alternate names, in English and in `lang`, of preferences reached by the result `id`.
fn preference_names(id: &str, lang: Lang) -> Vec<String> {
    let keys = if id == "preferences:User Interface#Title Bar" {
        &["systemTitleBar", "appTitleBar"][..]
    } else if let Some((.., key)) = TOOL_PREFERENCES.iter().find(|(tool, label, _)| id == format!("tool:{tool}#{label}")) {
        std::slice::from_ref(key)
    } else {
        &[]
    };
    keys.iter()
        .filter_map(|key| vectorcraft_engine::cmd::prefscmds::spec(key))
        .flat_map(|spec| <[String; 2]>::from(in_both(lang, spec.label)))
        .collect()
}

/// The results in `lang` of [`TOOL_PREFERENCES`], which the palette lists while the other settings are not listed:
/// each shows its control, as its result in [`entries`] does. `windows` are the palette's other results.
pub(super) fn tool_preferences(lang: Lang, windows: &[HelpEntry]) -> Vec<HelpEntry> {
    let mut found = Settings::new(lang, windows);
    for (tool, label, _) in TOOL_PREFERENCES {
        found.add_tool(tool, &[*label]);
    }
    found.finish()
}

/// The settings' results in `lang` for the windows `windows` open (the palette's other results): Preferences pages, then
/// panels, dialogs and effects. A window `windows` does not list has none.
pub(super) fn entries(app: &VectorcraftApp, lang: Lang, windows: &[HelpEntry]) -> Vec<HelpEntry> {
    let mut found = Settings::new(lang, windows);
    for setting in crate::prefs_dialog::setting_names(app, lang) {
        let target = format!("preferences:{}", setting.page);
        let window = found.at.get(target.as_str()).map(|e| (english_of(e).to_string(), e.label().as_str().to_string()));
        if let Some(key) = setting.key {
            // Of two rows of a page with one name, the first is listed.
            let id = format!("{target}#{}", plain(&setting.english));
            found.commands.entry(id).or_insert_with(|| crate::prefs_dialog::setting_command(key));
        }
        found.add(&target, window, PANEL_ORDER, [(setting.english, setting.shown)]);
    }
    for (panel, labels) in PANELS {
        let target = format!("panel:{panel}");
        let names = labels.iter().filter(|label| setting_shown(app, &target, label)).map(|label| in_both(lang, label));
        found.add(&target, None, PANEL_ORDER, names);
    }
    for (target, words) in SHARED {
        let names = words.iter().filter(|(_, english)| setting_shown(app, target, english)).map(|(id, english)| {
            let override_label = match *target {
                "panel:paragraph" => crate::panels::paragraph::control_word_overrides(lang).find_map(|(word, label)| (word == *id).then_some(label)),
                "panel:stroke" if *id == crate::panels::stroke::MITER_LIMIT.id => crate::panels::stroke::miter_limit_override(lang),
                _ => None,
            };
            (english.to_string(), override_label.unwrap_or_else(|| tr_id(lang, id, english)).to_string())
        });
        let order = if target.starts_with("panel:") { PANEL_ORDER } else { DIALOG_ORDER };
        found.add(target, None, order, names);
    }
    // The Color panel shows the sliders of one color model at a time.
    let cmyk = CmykModel::new(CmykConverter::coated().clone());
    let models: [&dyn ColorModel; 5] = [&RgbModel, &HsbModel, &cmyk, &GrayModel, &LabModel];
    let channels: Vec<_> = models.iter().flat_map(|model| model.channels()).map(|channel| in_both(lang, channel.name)).collect();
    found.add("panel:color", None, PANEL_ORDER, channels);
    for dialog in DIALOGS {
        let names = dialog.labels.iter().filter(|label| setting_shown(app, dialog.command, label)).map(|label| in_both(lang, label));
        let grouped = dialog.groups.iter().flat_map(|(heading, labels)| labels.iter().map(|label| in_group(lang, heading, label)));
        found.add(dialog.command, dialog.title.map(|title| in_both(lang, title)), DIALOG_ORDER, names.chain(grouped));
    }
    let sides = |lang| in_language(lang, crate::dialogs::transform_each::setting_labels);
    found.add("object.transformEach", None, DIALOG_ORDER, sides(Lang::EN).into_iter().zip(sides(lang)));
    for (command, keys) in KEYED {
        found.add(command, None, DIALOG_ORDER, keys.iter().map(|key| crate::dialogs::command::row_name(lang, command, key)));
    }
    for (command, title, keys) in PARAMETERS {
        let names = keys.iter().map(|key| crate::dialogs::command::row_name(lang, command, key));
        let heading = (title.to_string(), crate::dialogs::command::heading_in(lang, title));
        found.add(command, Some(heading), DIALOG_ORDER, names);
    }
    for (tool, labels) in TOOL_OPTIONS {
        found.add_tool(tool, labels);
    }
    // The preferences whose control is on a panel or in a dialog, by their own names, which can differ from the control's.
    for moved in crate::prefs_dialog::moved::MOVED {
        let order = if moved.target.starts_with("panel:") { PANEL_ORDER } else { DIALOG_ORDER };
        found.add(moved.target, None, order, spec(moved.key).map(|sp| in_both(lang, sp.label)));
    }
    let mut effects = crate::dialogs::effect_params::RowNames::new(app);
    for window in windows {
        let Some(id) = window.ids().first() else { continue };
        if let Some(effect) = id.strip_prefix("effect:") {
            if window.command().id == "effect.dialog" {
                let names = if vectorcraft_effects::is_three_d(effect) {
                    // The 3D and Materials panel shows the settings of the selected object's 3D effect.
                    found.add("panel:threeD", None, PANEL_ORDER, setting_names(app, lang, effect, Place::Panel));
                    setting_names(app, lang, effect, Place::Dialog)
                } else {
                    effects.of(lang, effect)
                };
                found.add(id, None, EFFECT_ORDER, names);
            }
        } else if let Some((target, params)) = crate::shortcut_editor::menu_target(id)
            && target == "ui.paramDialog"
            && !has_own_dialog(id)
            && let Some(opening) = params["params"].as_object()
        {
            found.add(id, None, DIALOG_ORDER, crate::dialogs::command::row_names(app, lang, id, opening));
        }
    }
    found.finish()
}

/// Whether the panel or dialog opened by `target` offers `label` with the current host and preferences.
fn setting_shown(app: &VectorcraftApp, target: &str, label: &str) -> bool {
    let prefs = &app.session.prefs;
    match (target, label) {
        ("panel:character", "Character Alignment" | "Insert Aki Left" | "Insert Aki Right" | "Tsume")
        | ("panel:openType", "Proportional Metrics" | "H or V Style" | "Roman Italics")
        | (
            "panel:paragraph",
            "Mojikumi Set"
            | "Before Latin Text"
            | "After Latin Text"
            | "Kinsoku Set"
            | "Kinsoku Shori Type"
            | "Kurikaeshi Moji Shori"
            | "Bunri-Kinshi"
            | "Korean Line Break Anywhere",
        ) => prefs.show_east_asian_options,
        ("panel:character", "Kashidas" | "Character Direction" | "Horizontal Diacritic Position" | "Vertical Diacritic Position")
        | ("panel:paragraph", "Insert Kashidas" | "Direction") => prefs.show_indic_options,
        ("file.print", "PPD:") => !cfg!(target_arch = "wasm32"),
        ("file.print", "Send PDF directly (bypass driver)") => cfg!(windows) && app.services.print.is_some(),
        ("file.exportForScreens", "Export to:" | "Export to the Document's Folder" | "Open Location after Export") => !crate::io::is_web(app),
        ("file.exportForScreens", "Create Sub-folders") => !prefs.export_for_screens_extended,
        ("file.exportForScreens", "Folders:" | "Export Preset:" | "Start at:" | "Preset:") => prefs.export_for_screens_extended,
        ("ui.packageDialog", "Location") => !crate::io::is_web(app),
        (
            "ui.cutDialog",
            "Connection:"
            | "Serial Port:"
            | "Speed (bits per second):"
            | "Address:"
            | "File or Device:"
            | "Blade Offset:"
            | "Force (g):"
            | "Vector Quality:"
            | "Smoothing:"
            | "Auto Unroll:",
        )
        | ("ui.labelPrintDialog", "Printer:" | "Connection:" | "Address:" | "Serial Port:" | "Speed (bits per second):" | "Flow Control:") => {
            !cfg!(target_arch = "wasm32")
        }
        #[cfg(not(target_arch = "wasm32"))]
        ("ui.cutDialog", "Cutter:") => vectorcraft_cut::device::USB,
        #[cfg(target_arch = "wasm32")]
        ("ui.cutDialog", "Cutter:") => false,
        _ => true,
    }
}

/// Does `ui.paramDialog` open a dialog of `command`'s own, not the generic one?
fn has_own_dialog(command: &str) -> bool {
    matches!(command, crate::dialogs::object_mosaic::COMMAND | crate::dialogs::find_replace::COMMAND)
}

/// The command that opens the window of a setting found in the result `target`, whose own command is `command`: a tool's
/// result chooses the tool, so its settings open the tool's options instead ([`TOOL_OPTIONS`]). A setting of a panel
/// that not every page shows opens its page ([`setting_command`]); `english` is the setting's name.
///
/// [`setting_command`]: crate::prefs_dialog::moved::setting_command
fn opening(target: &str, english: &str, command: &CommandRef) -> CommandRef {
    match target.strip_prefix("tool:") {
        Some(tool) => CommandRef::with_params("tool.options", serde_json::json!({ "tool": tool })),
        None => crate::prefs_dialog::moved::setting_command(target, english).unwrap_or_else(|| command.clone()),
    }
}

/// The label `english` with its translation.
fn in_both(lang: Lang, english: &'static str) -> Name {
    (english.to_string(), tr(lang, english).to_string())
}

/// The label `label` after the heading `heading` of its group, with their translations.
fn in_group(lang: Lang, heading: &'static str, label: &'static str) -> Name {
    (format!("{heading} {label}"), format!("{} {}", tr(lang, heading), tr(lang, label)))
}

/// The English name of the result `e`.
pub(super) fn english_of(e: &HelpEntry) -> &str {
    e.english().unwrap_or_else(|| e.label()).as_str()
}

/// A row's label without the colon or ellipsis that ends it.
pub(super) fn plain(label: &str) -> &str {
    without_ellipsis(label.trim_end().trim_end_matches([':', '：']).trim_end())
}

/// The name of the window that the plug-in item `target` opens, whose result is `opens`: the plug-in's whole name, which
/// can have ` › ` in it, with the item's id after it when the result shows the id. None for any other result.
fn plugin_window(target: &str, opens: &HelpEntry) -> Option<Name> {
    let in_english = crate::dialogs::plugin::item_label_in(target, Lang::EN.code())?;
    // A query matches the manifest's own text where the UI language's name of the plug-in is a translation.
    let own = crate::shortcut_editor::own_plugin_text_of(target).map(|(_, label)| label);
    let english = own.as_deref().unwrap_or(in_english);
    let id = format!(" ({target})");
    let english = if opens.label().as_str().ends_with(&id) { format!("{english}{id}") } else { without_ellipsis(english).to_string() };
    Some((english, own_label(opens).to_string()))
}

/// A setting found in a window.
struct Setting<'a> {
    /// The result that opens the window, and its id.
    opens: &'a HelpEntry,
    target: &'a str,
    id: String,
    order: u8,
    name: Name,
    /// The result's label in English and in the interface language, with the window's short name.
    english: String,
    shown: String,
}

/// The label of a setting's result.
pub(super) const SETTING_NAME: &str = tl_later!("{setting}, in {window}");

/// `template` ([`SETTING_NAME`] or its translation) for `setting` in `window`.
pub(super) fn named(template: &str, setting: &str, window: &str) -> String {
    fmt(template, &[("setting", setting), ("window", window)])
}

/// The results found so far.
struct Settings<'a> {
    lang: Lang,
    /// The result of each window by its id.
    at: HashMap<&'a str, &'a HelpEntry>,
    /// The ids of the settings listed: a window that shows a label twice has one result for it.
    listed: HashSet<String>,
    /// The commands of the settings that a pick changes or opens a page at, by their ids. A pick of any other setting
    /// opens its window.
    commands: HashMap<String, CommandRef>,
    entries: Vec<Setting<'a>>,
}

impl<'a> Settings<'a> {
    fn new(lang: Lang, windows: &'a [HelpEntry]) -> Settings<'a> {
        let at = windows.iter().filter_map(|e| Some((e.ids().first()?.as_str(), e))).collect();
        Settings { lang, at, listed: HashSet::new(), commands: HashMap::new(), entries: Vec::new() }
    }

    /// Adds each of `names` as a setting of the window that the result `target` opens. The window is named `window`, or
    /// as `target` is, without its menu path. A name that is the window's own (Free Distort's box) is left out: the
    /// window's result has it.
    fn add(&mut self, target: &str, window: Option<Name>, order: u8, names: impl IntoIterator<Item = Name>) {
        let Some((&target, &opens)) = self.at.get_key_value(target) else { return };
        let (english_window, shown_window) = window
            .or_else(|| plugin_window(target, opens))
            .unwrap_or_else(|| (last_segment(english_of(opens)).to_string(), last_segment(opens.label().as_str()).to_string()));
        for name in names {
            let (english, shown) = (plain(&name.0), plain(&name.1));
            let id = format!("{target}#{english}");
            let windows_own = english == english_window && shown == shown_window;
            if english.is_empty() || shown.is_empty() || windows_own || !self.listed.insert(id.clone()) {
                continue;
            }
            self.entries.push(Setting {
                opens,
                target,
                id,
                order,
                english: named(SETTING_NAME, english, &english_window),
                shown: named(tr(self.lang, SETTING_NAME), shown, &shown_window),
                name,
            });
        }
    }

    /// Adds each of `labels` as a setting of the options of `tool` ([`TOOL_OPTIONS`]).
    fn add_tool(&mut self, tool: &str, labels: &[&'static str]) {
        let lang = self.lang;
        let title = || {
            if crate::dialogs::shapes::OPTION_TOOLS.contains(&tool) {
                crate::dialogs::shapes::options_title(tool)
            } else {
                crate::dialogs::tool_options::title(tool)
            }
        };
        let names = labels.iter().copied().map(|label| in_both(lang, label));
        self.add(&format!("tool:{tool}"), Some((in_language(Lang::EN, title), in_language(lang, title))), DIALOG_ORDER, names);
    }

    /// The results of the settings found. Where two windows would give results the same label, as Object › Rasterize and
    /// Effect › Rasterize do, both name their window with its menu path.
    fn finish(self) -> Vec<HelpEntry> {
        let mut first = HashMap::new();
        let mut collisions = HashSet::new();
        for entry in &self.entries {
            let target = first.entry(entry.shown.as_str()).or_insert(entry.target);
            if *target != entry.target {
                collisions.insert(entry.shown.clone());
            }
        }
        self.entries
            .into_iter()
            .map(|entry| {
                let opens = entry.opens;
                let (english, shown) = if collisions.contains(entry.shown.as_str()) {
                    (
                        named(SETTING_NAME, plain(&entry.name.0), without_ellipsis(english_of(opens))),
                        named(tr(self.lang, SETTING_NAME), plain(&entry.name.1), without_ellipsis(&full_name(opens))),
                    )
                } else {
                    (entry.english, entry.shown)
                };
                // Sharing the window's command lets recents resolve to the window's own entry.
                let own = self.commands.get(&entry.id).cloned();
                let command = own.unwrap_or_else(|| opening(entry.target, plain(&entry.name.0), opens.command()));
                // The names of its preference are searched as ids too: the description words leave out "the", so the
                // whole name would not be found among them. The first id stays the entry's own.
                let names = preference_names(&entry.id, self.lang);
                let words = (!names.is_empty()).then(|| names.join("\n"));
                let ids = std::iter::once(entry.id).chain(names);
                let mut result = HelpEntry::new(command, shown).with_english(english).with_ids(ids).with_tie_order(entry.order);
                if let Some(words) = words {
                    result = result.with_words(words);
                }
                if let Some(home) = opens.home() {
                    result = result.with_home(home.clone());
                }
                if let Some(icon) = opens.icon() {
                    result = result.with_icon(icon.clone());
                }
                result
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "tests_settings.rs"]
mod tests;
