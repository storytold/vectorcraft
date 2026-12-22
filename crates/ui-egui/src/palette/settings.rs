//! The palette's results for the settings inside windows: one per setting that the tables here and the row builders of
//! Preferences and the effect dialogs name, shown as "Label, in Window". Its pick runs the command that opens that window. The palette lists them while
//! Preferences › General › Search Commands Also Finds Settings Inside Panels and Dialogs is on.
//!
//! The results do not follow the selection, as the palette's other results do not: a window that shows a setting only
//! for some selections, such as Repeat Options' Grid Type for a grid repeat, has a result for it at any time.
//! So has a panel whose Hide Options leaves the setting out: Show Options in the panel's menu brings it back.
//!
//! The palette lists a command once, so a window takes one row of a search: its own result or the setting that matches
//! the query best.

use std::collections::{HashMap, HashSet};

use craft::ui::menu::HelpEntry;

use super::{full_name, last_segment, without_ellipsis};
use crate::VectorcraftApp;
use crate::i18n::{Lang, fmt, in_language, tr, tr_id};

/// A setting's name in English and in the interface language.
type Name = (String, String);

/// The place of these results among results that match a query equally well: after every command ([`super::tie_order`]),
/// the settings of Preferences pages and panels first, then those of dialogs, then those of effects.
const PANEL_ORDER: u8 = 6;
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
            "Corner Radius",
            "Scale Corners",
            "Scale Strokes & Effects",
            "Align to Pixel Grid",
            "Pie Start Angle",
            "Pie End Angle",
            "Invert Pie",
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
    ("attributes", &["Overprint Fill", "Overprint Stroke", "Fill Rule", "Image Map:", "URL:", "Note:"]),
    (
        "patternOptions",
        &[
            "Tile Type:",
            "Brick Offset:",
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
            "View",
            "Mode:",
            "Palette:",
            "Colors:",
            "Threshold",
            "Paths",
            "Corners",
            "Noise",
            "Method:",
            "Fills",
            "Strokes",
            "Snap Curves To Lines",
            "Auto Grouping",
            "Gradients",
            "Ignore Color",
        ],
    ),
    ("blend", &["Spacing:", "Distance:", "Steps:", "Orientation:", "Direction:", "Type:", "Ramp:", "Shift:", "Create Spine:"]),
    (
        "repeater",
        &[
            "Mode:",
            "Shape:",
            "Spacing:",
            "Gap:",
            "Amplitude:",
            "Frequency:",
            "Copy Scale:",
            "Rotate by Path",
            "Scaled Path",
            "Random Seed:",
            "Minimum Separation:",
            "Geometry:",
            "Content:",
            "Rotation:",
            "Colorizer:",
            "Scaling:",
            "Scale Min:",
            "Scale Max:",
            "Rotate by Tone",
        ],
    ),
    ("character", &["Style", "Character Alignment", "Kashidas", "Character Direction", "Fractional Widths", "No Break"]),
    (
        "paragraph",
        &[
            "Insert Kashidas",
            "Mojikumi Set",
            "Kinsoku Set",
            "Kinsoku Shori Type",
            "Roman Hanging Punctuation",
            "Kurikaeshi Moji Shori",
            "Bunri-Kinshi",
            "Korean Line Break Anywhere",
        ],
    ),
    ("tabs", &["Leader:", "Align On:"]),
    ("assetExport", &["Format:"]),
    (
        "colorWheel",
        &[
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
    ("colorThemes", &["Color Mode:", "Rule:"]),
    ("cssProperties", &["Absolute Position", "Width and Height", "Unnamed Objects", "Rasterize Unsupported Art"]),
    ("flattenerPreview", &["Highlight", "Overprints:", "Preset:"]),
    ("navigator", &["View Artboard Contents Only"]),
    ("preflight", &["Output:", "Minimum PPI:", "Active Artboard Only"]),
    ("separations", &["Overprint Preview (separations)", "Show Single Plates in Black", "Proof Colors", "Simulate Paper"]),
    ("threeD", &["Object type", "Roughness", "Metallic"]),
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
            ("strokeEditor.dashedLine", "Dashed line"),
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
        ],
    ),
    (
        "panel:paragraph",
        &[
            ("paragraph.startIndent", "Indent left margin"),
            ("paragraph.endIndent", "Indent right margin"),
            ("paragraph.firstLineIndent", "Indent first line"),
            ("paragraph.spaceBefore", "Add space before paragraph"),
            ("paragraph.spaceAfter", "Add space after paragraph"),
            ("paragraph.hyphenate", "Hyphenate"),
        ],
    ),
    (
        "panel:transform",
        &[
            ("transform.referencePointName", "Reference point"),
            ("transform.xName", "X position"),
            ("transform.yName", "Y position"),
            ("transform.wName", "Width"),
            ("transform.hName", "Height"),
            ("transform.link", "Maintain aspect ratio"),
        ],
    ),
    ("edit.findReplace", &[("find.matchCase", "Match case"), ("find.findWholeWordsOnly", "Find whole words only")]),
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
}

const fn dialog(command: &'static str, labels: &'static [&'static str]) -> Dialog {
    Dialog { command, title: None, labels }
}

const fn titled(command: &'static str, title: &'static str, labels: &'static [&'static str]) -> Dialog {
    Dialog { command, title: Some(title), labels }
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
            "Color Mode:",
        ],
    ),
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
        ],
    ),
    dialog(
        "ui.newArtboard",
        &[
            "Reference Point:",
            "Show Center Mark",
            "Show Cross Hairs",
            "Show Video Safe Areas",
            "Video Ruler Pixel Aspect Ratio:",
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
            "Range:",
            "Skip Blank Artboards",
            "Ignore Artboards (all the art as one page)",
            "PPD:",
            "Orientation:",
            "Print Layers:",
            "Placement:",
            "Scaling:",
            "Overlap:",
            "Tile Range:",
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
            "Use document bleed settings",
            "Automatic flatness",
            "Download:",
            "Printer profile:",
            "Rendering intent:",
            "Print as Bitmap",
        ],
    ),
    dialog(
        "file.exportForScreens",
        &[
            "Scale",
            "Suffix",
            "Format",
            "Prefix:",
            "Filename Pattern",
            "Export to:",
            "Include Bleed",
            "Include Artboard Fill",
            "Open Location after Export",
            "Create Sub-folders",
            "Folders:",
            "Export PDFs As:",
            "Export Preset:",
            "Start at:",
        ],
    ),
    dialog("document.exportForOffice", &["Resolution:", "Artboard:", "Transparent Background"]),
    dialog("file.info", &["Document Title:", "Author:", "Description:", "Rating:", "Keywords:", "Copyright Status:", "Copyright Notice:"]),
    dialog(
        "ui.cutDialog",
        &["Machine:", "Tool:", "Tool Condition:", "Passes:", "Mirror Horizontally", "Mirror Vertically", "Cutter:", "Serial Port:"],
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
    dialog("object.move", &["Horizontal", "Vertical", "Distance", "Angle", "Transform Objects", "Transform Patterns"]),
    dialog("object.rotate", &["Angle", "Transform Objects", "Transform Patterns"]),
    dialog("object.scale", &["Uniform", "Scale Corners", "Scale Strokes & Effects", "Transform Objects", "Transform Patterns"]),
    dialog("object.reflect", &["Angle", "Transform Objects", "Transform Patterns"]),
    dialog("object.shear", &["Axis Angle", "Transform Objects", "Transform Patterns"]),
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
            "Measure Gaps Between",
            "Cut Stroke Swatch",
            "Fill the Artboard",
            "Margin",
            "Bridges",
            "Bridge Width",
            "Bridge Placement",
        ],
    ),
    dialog("object.path.splitIntoGrid", &["Rows:", "Columns:", "Gutter:", "Total:", "Add Guides"]),
    titled("object.blend.options", "Blend Options", &["Spacing:", "Orientation:"]),
    titled(
        "object.envelope.options",
        "Envelope Options",
        &["Anti-Alias", "Preserve Shape Using:", "Fidelity:", "Distort Appearance", "Distort Linear Gradients", "Distort Pattern Fills"],
    ),
    titled("object.envelope.makeWithWarp", "Warp Options", &["Style:", "Bend:", "Horizontal:", "Vertical:"]),
    titled("object.envelope.makeWithMesh", "Envelope Mesh", &["Rows:", "Columns:"]),
    dialog("ui.expandDialog", &["Object", "Fill", "Stroke", "Objects"]),
    // The command scrolls the Separations Preview panel to its Color Settings section.
    dialog(
        "edit.colorSettings",
        &["RGB:", "CMYK:", "Intent:", "Use Black Point Compensation", "RGB Policy:", "CMYK Policy:", "Profile Mismatches:", "Missing Profiles:"],
    ),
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
    dialog("object.pathfinder.options", &["Precision:", "Remove Redundant Points"]),
    dialog("object.createObjectMosaic", &["Resize Using Percentages", "Delete Raster"]),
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
            "Invert",
            "Clip to Art",
            "Screening",
            "Minimum Dot",
            "Spread",
            "Seed",
            "Keep Original",
        ],
    ),
    titled("ui.livePaintGapOptions", "Gap Options", &["Gap Detection", "Paint Stops At", "Custom", "Gap Preview Color"]),
    dialog("artboard.rearrange", &["Layout:", "Layout Order:", "Rows:", "Columns:", "Spacing:", "Move Artwork with Artboard"]),
    titled(
        "graph.setType",
        "Graph Type",
        &[
            "Value Axis",
            "Add Drop Shadow",
            "First Row in Front",
            "Add Legend Across Top",
            "First Column in Front",
            "Column Width",
            "Cluster Width",
            "Mark Data Points",
            "Edge-to-Edge Lines",
            "Connect Data Points",
            "Draw Filled Lines",
            "Override Calculated Values",
            "Tick Marks per Division",
        ],
    ),
    titled("graph.setData", "Graph Data", &["Number of Decimals:", "Column Width:"]),
    titled("graph.column", "Graph Column", &["Column Type:", "Each Design Represents:", "For Fractions:"]),
    dialog("ui.bulletsAndNumbering", &["Level:", "Bullet Character:", "Number Style:", "Start at:", "Left Indent:", "First Line Indent:"]),
    dialog("ui.justification", &["Word Spacing", "Letter Spacing", "Glyph Scaling", "Auto Leading:", "Single Word Justification:"]),
    dialog(
        "ui.hyphenation",
        &["Words Longer Than:", "After First:", "Before Last:", "Hyphen Limit:", "Hyphenation Zone:", "Hyphenate Capitalized Words"],
    ),
    dialog("ui.warichuSettings", &["Lines:", "Line Gap:", "Scale:", "Alignment:", "Characters Before Break:", "Characters After Break:"]),
    dialog("ui.tateChuYokoSettings", &["Up/Down:", "Left/Right:"]),
    dialog("type.smartPunctuation", &["Smart Quotes", "Smart Spaces", "En, Em Dashes", "Ellipses", "Expert Fractions", "Report Results"]),
    dialog("edit.findReplace", &["Search Backwards", "Check Hidden Layers", "Check Locked Layers"]),
    dialog("ui.corners", &["Corner:", "Radius:"]),
    dialog("ui.colorBalanceDialog", &["Convert", "Fill", "Stroke"]),
    dialog("ui.saturateDialog", &["Intensity"]),
    dialog("ui.indexedColorDialog", &["Reduction", "Colors", "Dither", "Amount"]),
    dialog("ui.newColorGroup", &["Create From:", "Convert Process to Global", "Include Swatches for Tints"]),
    dialog("ui.recolorDialog", &["Colors:", "Harmony Rules", "Limit to Library:", "Temperature", "Luminosity"]),
    dialog("ui.spotColors", &["Lab Spot Colors:"]),
    dialog("ui.symbolOptions", &["Export Type:", "Symbol Type:", "Registration:", "Enable Guides for 9-Slice Scaling", "Align to Pixel Grid"]),
    titled("ui.layerOptions", "Layer Options", &["Color:", "Template", "Dim Images to:"]),
    titled("ui.layersPanelOptions", "Layers Panel Options", &["Row Size:", "Show Layers Only"]),
    dialog("ui.placementOptionsDialog", &["Preserve:", "Alignment:", "Clip to Bounding Box"]),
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

/// The fields of the Transform dialogs that [`DIALOGS`] does not have because the dialogs name them by their keys.
const TRANSFORMS: &[(&str, &[&str])] = &[("object.scale", &["sx", "sy"]), ("object.reflect", &["axis"]), ("object.shear", &["angle", "axis"])];

/// The settings' results in `lang` for the windows `windows` open (the palette's other results): Preferences pages, then
/// panels, dialogs and effects. A window `windows` does not list has none.
pub(super) fn entries(app: &VectorcraftApp, lang: Lang, windows: &[HelpEntry]) -> Vec<HelpEntry> {
    let mut found = Settings::new(lang, windows);
    for (page, english, shown) in crate::prefs_dialog::setting_names(app, lang) {
        let target = format!("preferences:{page}");
        let window = found.at.get(target.as_str()).map(|e| (english_of(e).to_string(), e.label().as_str().to_string()));
        found.add(&target, window, PANEL_ORDER, [(english, shown)]);
    }
    for (panel, labels) in PANELS {
        let target = format!("panel:{panel}");
        let names = labels.iter().filter(|label| setting_shown(app, &target, label)).map(|label| in_both(lang, label));
        found.add(&target, None, PANEL_ORDER, names);
    }
    for (target, words) in SHARED {
        let names = words.iter().map(|(id, english)| {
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
    for dialog in DIALOGS {
        let names = dialog.labels.iter().filter(|label| setting_shown(app, dialog.command, label)).map(|label| in_both(lang, label));
        found.add(dialog.command, dialog.title.map(|title| in_both(lang, title)), DIALOG_ORDER, names);
    }
    let sides = |lang| in_language(lang, crate::dialogs::transform_each::setting_labels);
    found.add("object.transformEach", None, DIALOG_ORDER, sides(Lang::EN).into_iter().zip(sides(lang)));
    for (command, keys) in TRANSFORMS {
        found.add(command, None, DIALOG_ORDER, keys.iter().map(|key| crate::dialogs::command::row_name(lang, command, key)));
    }
    for (command, title, keys) in PARAMETERS {
        let names = keys.iter().map(|key| crate::dialogs::command::row_name(lang, command, key));
        let heading = (title.to_string(), crate::dialogs::command::heading_in(lang, title));
        found.add(command, Some(heading), DIALOG_ORDER, names);
    }
    let mut effects = crate::dialogs::effect_params::RowNames::new(app);
    for window in windows {
        let Some(id) = window.ids().first() else { continue };
        if let Some(effect) = id.strip_prefix("effect:") {
            if window.command().id == "effect.dialog" {
                let names = if vectorcraft_effects::is_three_d(effect) {
                    crate::dialogs::three_d::setting_names(app, lang, effect)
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
        ("panel:character", "Character Alignment")
        | (
            "panel:paragraph",
            "Mojikumi Set" | "Kinsoku Set" | "Kinsoku Shori Type" | "Kurikaeshi Moji Shori" | "Bunri-Kinshi" | "Korean Line Break Anywhere",
        ) => prefs.show_east_asian_options,
        ("panel:character", "Kashidas" | "Character Direction") | ("panel:paragraph", "Insert Kashidas") => prefs.show_indic_options,
        ("file.print", "PPD:") => !cfg!(target_arch = "wasm32"),
        ("file.exportForScreens", "Export to:" | "Open Location after Export") => !crate::io::is_web(app),
        ("file.exportForScreens", "Create Sub-folders") => !prefs.export_for_screens_extended,
        ("file.exportForScreens", "Folders:" | "Export Preset:" | "Start at:") => prefs.export_for_screens_extended,
        ("ui.packageDialog", "Location") => !crate::io::is_web(app),
        ("ui.cutDialog", "Serial Port:") => !cfg!(target_arch = "wasm32"),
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

/// The label `english` with its translation.
fn in_both(lang: Lang, english: &'static str) -> Name {
    (english.to_string(), tr(lang, english).to_string())
}

/// The English name of the result `e`.
fn english_of(e: &HelpEntry) -> &str {
    e.english().unwrap_or_else(|| e.label()).as_str()
}

/// A row's label without the colon or ellipsis that ends it.
fn plain(label: &str) -> &str {
    without_ellipsis(label.trim_end().trim_end_matches([':', '：']).trim_end())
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
const SETTING_NAME: &str = tl_later!("{setting}, in {window}");

/// `template` ([`SETTING_NAME`] or its translation) for `setting` in `window`.
fn named(template: &str, setting: &str, window: &str) -> String {
    fmt(template, &[("setting", setting), ("window", window)])
}

/// The results found so far.
struct Settings<'a> {
    lang: Lang,
    /// The result of each window by its id.
    at: HashMap<&'a str, &'a HelpEntry>,
    /// The ids of the settings listed: a window that shows a label twice has one result for it.
    listed: HashSet<String>,
    entries: Vec<Setting<'a>>,
}

impl<'a> Settings<'a> {
    fn new(lang: Lang, windows: &'a [HelpEntry]) -> Settings<'a> {
        let at = windows.iter().filter_map(|e| Some((e.ids().first()?.as_str(), e))).collect();
        Settings { lang, at, listed: HashSet::new(), entries: Vec::new() }
    }

    /// Adds each of `names` as a setting of the window that the result `target` opens. The window is named `window`, or
    /// as `target` is, without its menu path. A name that is the window's own (Free Distort's box) is left out: the
    /// window's result has it.
    fn add(&mut self, target: &str, window: Option<Name>, order: u8, names: impl IntoIterator<Item = Name>) {
        let Some((&target, &opens)) = self.at.get_key_value(target) else { return };
        let (english_window, shown_window) =
            window.unwrap_or_else(|| (last_segment(english_of(opens)).to_string(), last_segment(opens.label().as_str()).to_string()));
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
                let mut result =
                    HelpEntry::new(opens.command().clone(), shown).with_english(english).with_ids([entry.id]).with_tie_order(entry.order);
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
