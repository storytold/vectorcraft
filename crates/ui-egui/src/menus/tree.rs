use super::slots::{NO_RECENT_FONTS, PERSPECTIVE_SLOTS, RECENT_FONT_IDS, RECENT_IDS, SAVED_SELECTION_IDS, SAVED_VIEW_IDS};
use super::submenus::{INSERT_BREAK, INSERT_SPECIAL, INSERT_WHITESPACE, PATH_EFFECTS, TYPE_SIZES, effect_menu, font_items, insert_items};
use super::{Node, Sep, c, cp, json, placeholder, sub};
use craft::keymap::CommandRef;
use craft::menu::{Item, ItemRole, Platforms};

use crate::closed_docs;
use crate::i18n::LangExt as _;

/// `label` running `id`, and with Shift+Alt held as it is chosen, `id` within the selected object's group.
fn within_group(label: &'static str, id: &'static str) -> Node {
    let held = craft::keymap::Mods { cmd: false, ctrl: false, alt: true, shift: true };
    let group = craft::ui::menu::Alternate::new(held, CommandRef::with_params(id, json!({ "scope": "group" })));
    Node::Item(Item::new(CommandRef::with_params(id, serde_json::Value::Null), label).alternate(group))
}

/// The in-window and native menu tree. The in-window bar skips the VectorCraft menu (see
/// `menu_bar`); the native Mac bar is composed from the whole tree (see `native_menu`).
/// `english_names` is Preferences › Type › Show Font Names in English (the Type → Font labels
/// follow it; tests use the default `true`).
/// The fixed rows only: none of the [`Listed`] names.
pub fn menu_tree() -> Vec<(&'static str, Vec<Node>)> {
    menu_tree_named(true, &Listed::default())
}

/// The names the menus list as rows of their own after their fixed rows.
#[derive(Default, Hash, PartialEq)]
pub struct Listed {
    /// Whether Object › Repeat › Radial, Grid and Mirror open Repeat Options after making the repeat
    /// (Preferences › General › Repeat), so their labels end in "…".
    pub repeat_options_on_make: bool,
    /// Whether Window lists Application Frame and Application Bar: the desktop app on macOS.
    pub application_frame: bool,
    /// Window › Workspace: the saved workspaces.
    pub workspaces: Vec<String>,
    /// Window › Toolbars: the toolbars made with New Toolbar.
    pub toolbars: Vec<String>,
    /// Effect › SVG Filters: the active document's filters that are not a default's.
    pub svg_filters: Vec<String>,
    /// Type › Recent Fonts: the font names in slot order. While the list is empty, a disabled "No Recent Fonts" row shows.
    pub recent_fonts: Vec<String>,
    /// Whether Window leaves out Generate Image: the window has no ArtCraft account page, or Use ArtCraft in This App is
    /// off.
    pub hide_generate_image: bool,
}

impl Listed {
    /// The names `app` holds now.
    pub fn of(app: &crate::VectorcraftApp) -> Listed {
        Listed {
            repeat_options_on_make: app.session.prefs.repeat_options_on_make,
            application_frame: crate::application_frame::listed(app),
            workspaces: app.ui.workspaces.set.saved.iter().map(|w| w.name.clone()).collect(),
            toolbars: app.ui.custom_toolbars.iter().map(|b| b.name.clone()).collect(),
            svg_filters: app.session.active().map(|st| crate::dialogs::svg_filter::own_names(&st.doc.svg_filters)).unwrap_or_default(),
            recent_fonts: app.recent_fonts().to_vec(),
            hide_generate_image: !crate::artcraft_generate::listed(app),
        }
    }
}

pub fn menu_tree_named(english_names: bool, listed: &Listed) -> Vec<(&'static str, Vec<Node>)> {
    let mut tree = built_in_tree(english_names, listed);
    crate::dialogs::plugin::place_commands(&mut tree);
    tree
}

/// The menus with each plug-in command in its plug-in's submenu, before
/// [`crate::dialogs::plugin::place_commands`] moves those whose manifest names another menu.
fn built_in_tree(english_names: bool, listed: &Listed) -> Vec<(&'static str, Vec<Node>)> {
    let panel = |label: &'static str, id: &'static str| cp(label, "window.panel", json!({ "panel": id, "toggle": true }));
    vec![
        (
            // The application menu, shown on macOS only: the layout merges it with the items the
            // other menus tag with a role (Settings, Quit). It stays first.
            "VectorCraft",
            app_menu(),
        ),
        (
            "File",
            vec![
                c("New…", "file.newDialog"),
                c("New from Template…", "file.newFromTemplate"),
                c("Open…", "file.open"),
                sub("Open With", crate::dialogs::plugin::open_with_menu()),
                sub("Open Recent Files", {
                    let mut v: Vec<Node> = RECENT_IDS.iter().map(|id| c("Recent File", id)).collect();
                    v.push(Sep);
                    v.push(c("Clear Recent Files", "file.clearRecent"));
                    v
                }),
                c("Show in Folder", "file.reveal"),
                Sep,
                c("Close", "file.close"),
                c("Close All", "file.closeAll"),
                sub("Reopen Closed Document", {
                    let mut v = vec![c("Last Closed", closed_docs::LAST), Sep];
                    v.extend(closed_docs::SLOTS.iter().map(|id| c("Closed Document", id)));
                    v
                }),
                c("Save", "file.save"),
                c("Save As…", "file.saveAs"),
                c("Save a Copy…", "file.saveCopy"),
                c("Save as Template…", "file.saveAsTemplate"),
                c("Save as PDF…", "file.export.pdf"),
                c("Save for Office Documents…", "document.exportForOffice"),
                c("Revert", "file.revert"),
                c("Save Changes to File Automatically", "file.saveToFileAutomatically"),
                Sep,
                c("Place…", "file.place"),
                Sep,
                sub(
                    "Export",
                    vec![
                        c("Export for Screens…", "file.exportForScreens"),
                        c("Export As…", "file.exportAs"),
                        c("Export As SVG…", "file.export.svg"),
                        c("Export As PNG…", "file.export.png"),
                        c("Save for Web (Legacy)…", "file.saveForWeb"),
                    ],
                ),
                c("Export Selection…", "file.exportSelection"),
                c("Export Selection as Multiple Assets…", "file.exportSelectionMultiple"),
                Sep,
                c("Package…", "ui.packageDialog"),
                sub("Scripts", crate::scripts_menu::items()),
                Sep,
                c("Document Setup…", "file.documentSetup"),
                sub(
                    "Document Color Mode",
                    vec![
                        cp("CMYK Color", "file.documentColorMode", json!({"mode": "cmyk"})),
                        cp("RGB Color", "file.documentColorMode", json!({"mode": "rgb"})),
                    ],
                ),
                // The New Document profiles, in New Document's order: each gives the open document its default fill,
                // stroke and font.
                sub(
                    "Use Profile Defaults",
                    vectorcraft_engine::cmd::newdoc::profile_names()
                        .map(|name| cp(name, "file.newProfiles.applyDefaults", json!({ "name": name })))
                        .collect(),
                ),
                c("File Info…", "file.info"),
                Sep,
                c("Print…", "file.print"),
                c("Cut…", "ui.cutDialog"),
                Sep,
                c("Exit", "app.quit").role(ItemRole::Quit),
            ],
        ),
        (
            "Edit",
            vec![
                c("Undo", "edit.undo"),
                c("Redo", "edit.redo"),
                Sep,
                c("Cut", "edit.cut"),
                c("Copy", "edit.copy"),
                c("Paste", "edit.paste"),
                c("Paste in Front", "edit.pasteInFront"),
                c("Paste in Back", "edit.pasteInBack"),
                c("Paste in Place", "edit.pasteInPlace"),
                c("Paste on All Artboards", "edit.pasteOnAllArtboards"),
                c("Paste without Formatting", "edit.pasteWithoutFormatting"),
                c("Clear", "edit.clear"),
                Sep,
                cp("Find and Replace…", "edit.findReplace", crate::dialogs::find_replace::menu_params()),
                cp("Find Next", "edit.findNext", json!({"find": ""})),
                sub("Spelling", vec![c("Auto Spell Check", "edit.autoSpellCheck"), c("Check Spelling…", crate::dialogs::check_spelling::COMMAND)]),
                // Edit › Edit Custom Dictionary…, beside Spelling, on the public Check and correct
                // spelling page.
                c("Edit Custom Dictionary…", crate::dialogs::custom_dictionary::COMMAND),
                Sep,
                sub(
                    "Edit Colors",
                    vec![
                        c("Recolor Artwork…", "ui.recolorDialog"),
                        sub(
                            "Recolor with Preset",
                            vec![
                                cp("1 Color Job…", "ui.recolorDialog", json!({"colors": 1, "preset": true})),
                                cp("2 Color Job…", "ui.recolorDialog", json!({"colors": 2, "preset": true})),
                                cp("3 Color Job…", "ui.recolorDialog", json!({"colors": 3, "preset": true})),
                                cp("Color Library…", "ui.recolorDialog", json!({"library": "", "preset": true})),
                            ],
                        ),
                        c("Adjust Color Balance…", "ui.colorBalanceDialog"),
                        c("Blend Front to Back", "edit.colors.blendFrontToBack"),
                        c("Blend Horizontally", "edit.colors.blendHorizontally"),
                        c("Blend Vertically", "edit.colors.blendVertically"),
                        c("Convert to CMY", "edit.colors.toCMY"),
                        c("Convert to CMYK", "edit.colors.toCMYK"),
                        c("Convert to Grayscale", "edit.colors.toGrayscale"),
                        c("Convert to Indexed Color…", "ui.indexedColorDialog"),
                        c("Convert to RGB", "edit.colors.toRGB"),
                        c("Invert Colors", "edit.colors.invert"),
                        cp(
                            "Overprint Black…",
                            "edit.colors.overprintBlack",
                            json!({"remove": false, "percentage": 100, "fill": true, "stroke": true, "includeCmyBlacks": false, "includeSpotBlacks": false}),
                        ),
                        c("Saturate…", "ui.saturateDialog"),
                    ],
                ),
                c("Edit Original", "links.editOriginal"),
                Sep,
                c("Transparency Flattener Presets…", "ui.flattenerPresetsDialog"),
                c("Print Presets…", "ui.printPresetsDialog"),
                c("PDF Presets…", "ui.pdfPresetsDialog"),
                c("Tracing Presets…", "ui.tracingPresetsDialog"),
                c("Perspective Grid Presets…", "ui.perspectivePresetsDialog"),
                Sep,
                c("Color Settings…", "edit.colorSettings"),
                c("Assign Profile…", "edit.assignProfile"),
                c("Refresh Monitor Profile", "view.refreshMonitorProfile"),
                Sep,
                c("Keyboard Shortcuts…", "edit.keyboardShortcuts"),
                c("Preferences…", "edit.preferences").role(ItemRole::Settings).platforms(not_mac()),
            ],
        ),
        (
            "Object",
            vec![
                sub("Transform", transform_items()),
                sub("Arrange", arrange_items()),
                sub(
                    "Align",
                    vec![
                        cp("Horizontal Align Left", "object.align", json!({"horizontal": "left"})),
                        cp("Horizontal Align Center", "object.align", json!({"horizontal": "center"})),
                        cp("Horizontal Align Right", "object.align", json!({"horizontal": "right"})),
                        Sep,
                        cp("Horizontal & Vertical Align Center", "object.align", json!({"horizontal": "center", "vertical": "center"})),
                        Sep,
                        cp("Vertical Align Top", "object.align", json!({"vertical": "top"})),
                        cp("Vertical Align Center", "object.align", json!({"vertical": "center"})),
                        cp("Vertical Align Bottom", "object.align", json!({"vertical": "bottom"})),
                        Sep,
                        // The Align panel's Align To choices, checked as the panel shows them.
                        c("Align to Selection", "align.toSelection"),
                        c("Align to Key Object", "align.toKeyObject"),
                        c("Align to Artboard", "align.toArtboard"),
                    ],
                ),
                // The Align panel's Distribute Objects and Distribute Spacing buttons: each item runs
                // what a click on its button runs (`crate::panels::align::run_button`).
                sub(
                    "Distribute",
                    vec![
                        c("Horizontal Distribute Left", "align.distributeHorizontalLeft"),
                        c("Horizontal Distribute Center", "align.distributeHorizontalCenter"),
                        c("Horizontal Distribute Right", "align.distributeHorizontalRight"),
                        Sep,
                        c("Vertical Distribute Top", "align.distributeVerticalTop"),
                        c("Vertical Distribute Center", "align.distributeVerticalCenter"),
                        c("Vertical Distribute Bottom", "align.distributeVerticalBottom"),
                        Sep,
                        c("Horizontal Distribute Space", "align.distributeHorizontalSpace"),
                        c("Vertical Distribute Space", "align.distributeVerticalSpace"),
                    ],
                ),
                Sep,
                c("Duplicate Linked", "symbol.duplicateLinked"),
                c("Group", "object.group"),
                c("Ungroup", "object.ungroup"),
                sub(
                    "Lock",
                    vec![c("Selection", "object.lock"), c("All Artwork Above", "object.lock.above"), c("Other Layers", "object.lock.otherLayers")],
                ),
                within_group("Unlock All", "object.unlockAll"),
                sub(
                    "Hide",
                    vec![
                        c("Selection", "object.hide"),
                        c("All Artwork Above", "object.hide.above"),
                        c("Other Layers", "object.hide.otherLayers"),
                        c("Unselected Artwork", "object.hide.unselected"),
                    ],
                ),
                within_group("Show All", "object.showAll"),
                Sep,
                c("Expand…", "ui.expandDialog"),
                c("Expand Appearance", "effect.expandAppearance"),
                c("Crop Image", "ui.cropImage"),
                c("Rasterize…", "object.rasterize"),
                cp("Create Gradient Mesh…", "object.mesh.create", json!({"rows": 4, "cols": 4, "appearance": "flat", "highlight": 100})),
                cp(
                    "Create Object Mosaic…",
                    "object.createObjectMosaic",
                    json!({"columns": 10, "rows": 10, "spacingX": 0, "spacingY": 0, "gray": false, "deleteRaster": false}),
                ),
                c("Vector Halftone…", "object.vectorHalftone"),
                c("Create Trim Marks", "object.createTrimMarks"),
                sub("Cutting", vec![c("Add Registration Marks", "cut.marks")]),
                c("Flatten Transparency…", "ui.flattenTransparencyDialog"),
                Sep,
                c("Make Pixel Perfect", "object.makePixelPerfect"),
                Sep,
                sub(
                    "Slice",
                    vec![
                        c("Make", "object.slice.make"),
                        c("Release", "object.slice.release"),
                        c("Create from Guides", "object.slice.fromGuides"),
                        c("Create from Selection", "object.slice.fromSelection"),
                        Sep,
                        c("Duplicate Slice", "object.slice.duplicate"),
                        c("Combine Slices", "object.slice.combine"),
                        c("Divide Slices…", "object.slice.divide"),
                        Sep,
                        c("Delete All", "object.slice.deleteAll"),
                        c("Slice Options…", "object.slice.options"),
                        c("Clip to Artboard", "object.slice.clipToArtboard"),
                    ],
                ),
                Sep,
                sub(
                    "Path",
                    vec![
                        c("Join", "path.join"),
                        c("Average…", "path.average"),
                        c("Average & Join…", "path.averageJoin"),
                        Sep,
                        c("Outline Stroke", "object.path.outlineStroke"),
                        c("Offset Path…", "object.path.offsetPath"),
                        c("Reverse Path Direction", "path.reverse"),
                        Sep,
                        c("Simplify…", "object.path.simplify"),
                        c("Smooth…", "object.path.smooth"),
                        c("Add Anchor Points", "object.path.addAnchorPoints"),
                        c("Remove Anchor Points", "path.removeAnchors"),
                        c("Divide Objects Below", "object.path.divideObjectsBelow"),
                        c("Split Into Grid…", "object.path.splitIntoGrid"),
                        Sep,
                        cp(
                            "Clean Up…",
                            "object.path.cleanUp",
                            json!({
                                "strayPoints": true,
                                "unpaintedObjects": true,
                                "emptyTextPaths": true,
                                "hairlineSlivers": false,
                                "sliverWidth": vectorcraft_engine::HAIRLINE_SLIVER_WIDTH
                            }),
                        ),
                    ],
                ),
                sub("Shape", vec![c("Convert to Shape", "object.shape.convertToShape"), c("Expand Shape", "object.expandShape")]),
                sub(
                    "Pattern",
                    vec![c("Make", "object.pattern.make"), c("Edit Pattern", "object.pattern.edit"), c("Tile Edge Color…", "ui.tileEdgeColor")],
                ),
                sub(
                    "Repeat",
                    vec![
                        c(if listed.repeat_options_on_make { "Radial…" } else { "Radial" }, "object.repeat.radial"),
                        c(if listed.repeat_options_on_make { "Grid…" } else { "Grid" }, "object.repeat.grid"),
                        c(if listed.repeat_options_on_make { "Mirror…" } else { "Mirror" }, "object.repeat.mirror"),
                        c("Repeater", "object.repeater.make"),
                        sub(
                            "Nest Repeat",
                            vec![
                                cp(if listed.repeat_options_on_make { "Radial…" } else { "Radial" }, "object.repeat.radial", json!({"nest": true})),
                                cp(if listed.repeat_options_on_make { "Grid…" } else { "Grid" }, "object.repeat.grid", json!({"nest": true})),
                                cp(if listed.repeat_options_on_make { "Mirror…" } else { "Mirror" }, "object.repeat.mirror", json!({"nest": true})),
                            ],
                        ),
                        Sep,
                        c("Release", "object.repeat.release"),
                        c("Convert to Symbol Set", "object.repeater.toSymbolSet"),
                        c("Options…", "object.repeat.options"),
                    ],
                ),
                sub(
                    "Intertwine",
                    vec![c("Make", "object.intertwine.make"), c("Edit", "object.intertwine.edit"), c("Release", "object.intertwine.release")],
                ),
                sub("Objects on Path", vec![c("Attach", "object.objectsOnPath.attach"), c("Expand", "object.objectsOnPath.expand")]),
                sub(
                    "Blend",
                    vec![
                        c("Make…", "object.blend.make"),
                        c("Release", "object.blend.release"),
                        Sep,
                        c("Blend Options…", "object.blend.options"),
                        Sep,
                        c("Expand", "object.blend.expand"),
                        Sep,
                        c("Replace Spine", "object.blend.replaceSpine"),
                        c("Reverse Spine", "object.blend.reverseSpine"),
                        c("Reverse Front to Back", "object.blend.reverseFrontToBack"),
                    ],
                ),
                sub(
                    "Envelope Distort",
                    vec![
                        // While an envelope is selected, Reset takes Make's place (`swapped_out`).
                        c("Make with Warp…", "object.envelope.makeWithWarp"),
                        c("Reset with Warp…", "object.envelope.resetWithWarp"),
                        c("Make with Mesh…", "object.envelope.makeWithMesh"),
                        c("Reset with Mesh…", "object.envelope.resetWithMesh"),
                        c("Make with Top Object", "object.envelope.makeWithTopObject"),
                        Sep,
                        c("Release", "object.envelope.release"),
                        c("Envelope Options…", "object.envelope.options"),
                        c("Expand", "object.envelope.expand"),
                        Sep,
                        c("Edit Contents", "object.envelope.editContents"),
                    ],
                ),
                sub(
                    "Mockup",
                    vec![
                        c("Make", "object.mockup.make"),
                        c("Replace Artwork", "object.mockup.replaceArtwork"),
                        c("Release", "object.mockup.release"),
                    ],
                ),
                sub(
                    "Perspective",
                    vec![
                        c("Attach to Active Plane", "perspective.attach"),
                        c("Release with Perspective", "perspective.release"),
                        c("Move Plane to Match Object", "perspective.plane.matchObject"),
                        c("Edit Text", "perspective.editText"),
                    ],
                ),
                sub(
                    "Live Paint",
                    vec![
                        c("Make", "livePaint.make"),
                        c("Merge", "livePaint.merge"),
                        c("Release", "livePaint.release"),
                        Sep,
                        c("Gap Options…", "ui.livePaintGapOptions"),
                        Sep,
                        c("Expand", "livePaint.expand"),
                    ],
                ),
                sub(
                    "Image Trace",
                    vec![
                        // Traced at once with the Default preset, as the Control bar's Image Trace
                        // button does; other presets come from its arrow or the Image Trace panel
                        // (#543: the "…" form asked for a preset's name in a text box).
                        cp("Make", "imageTrace.make", json!({"preset": "Default"})),
                        cp("Make and Expand", "imageTrace.makeAndExpand", json!({"preset": "Default"})),
                        c("Release", "imageTrace.release"),
                        c("Expand", "imageTrace.expand"),
                    ],
                ),
                // Opens the Concept to Vector panel for the selected image or Image Trace object.
                c("Concept to Vector…", crate::panels::concept_vector::OPEN),
                sub(
                    "Text Wrap",
                    vec![
                        c("Make", "object.textWrap.make"),
                        c("Release", "object.textWrap.release"),
                        c("Text Wrap Options…", "object.textWrap.options"),
                    ],
                ),
                Sep,
                sub(
                    "Clipping Mask",
                    vec![
                        c("Make", "object.clippingMask.make"),
                        c("Release", "object.clippingMask.release"),
                        c("Edit Contents", "object.clippingMask.editContents"),
                        c("Edit Clipping Path", "object.clippingMask.editMask"),
                    ],
                ),
                sub("Compound Path", vec![c("Make", "object.compoundPath.make"), c("Release", "object.compoundPath.release")]),
                sub(
                    "Artboards",
                    vec![
                        c("Convert to Artboards", "artboard.convertToArtboards"),
                        c("Rearrange All Artboards…", "artboard.rearrange"),
                        Sep,
                        c("Fit to Artwork Bounds", "artboard.fitToArt"),
                        c("Fit to Selected Art", "artboard.fitToSelection"),
                    ],
                ),
                sub(
                    "Graph",
                    vec![
                        c("Type…", "graph.setType"),
                        c("Data…", "graph.setData"),
                        c("Design…", "graph.design"),
                        c("Column…", "graph.column"),
                        c("Marker…", "graph.marker"),
                    ],
                ),
                sub(
                    "Collect for Export",
                    vec![
                        cp("As Single Asset", "ui.collectForExport", json!({"multiple": false})),
                        cp("As Multiple Assets", "ui.collectForExport", json!({"multiple": true})),
                    ],
                ),
                Sep,
                sub(
                    "Plug-ins",
                    [crate::dialogs::plugin::last_filter_menu(), crate::addons::plugin_menu(), crate::dialogs::plugin::object_menu()].concat(),
                ),
            ],
        ),
        (
            "Type",
            vec![
                sub("Font", font_items(english_names)),
                // With no font used yet, the submenu still opens, to its disabled "No Recent Fonts" row.
                sub("Recent Fonts", {
                    let mut v: Vec<Node> = RECENT_FONT_IDS.iter().map(|id| c("Recent Font", id)).collect();
                    if listed.recent_fonts.is_empty() {
                        v.push(placeholder(NO_RECENT_FONTS));
                    }
                    v
                })
                .open_with_disabled_children(true),
                sub(
                    "Size",
                    TYPE_SIZES
                        .iter()
                        .map(|(l, n)| cp(l, "text.setStyle", json!({ "size": n })))
                        .chain([Sep, c("Other…", "type.highlightFontSize")])
                        .collect(),
                ),
                c("Bold", "type.bold"),
                c("Italic", "type.italic"),
                Sep,
                panel("Glyphs", "glyphs"),
                sub("Insert Special Character", insert_items(INSERT_SPECIAL)),
                sub("Insert Whitespace Character", insert_items(INSERT_WHITESPACE)),
                sub("Insert Break Character", insert_items(INSERT_BREAK)),
                Sep,
                c("Convert To Area Type", "type.convertToAreaType"),
                c("Convert To Point Type", "type.convertToPointType"),
                c("Area Type Options…", "text.areaOptions"),
                sub(
                    "Type on a Path",
                    PATH_EFFECTS
                        .iter()
                        .map(|&(label, effect)| cp(label, "type.pathOptions", json!({ "effect": effect })))
                        .chain([
                            Sep,
                            c("Center on Top", "type.pathCenter.top"),
                            c("Center on Bottom", "type.pathCenter.bottom"),
                            Sep,
                            c("Type on a Path Options…", "type.pathOptions"),
                        ])
                        .collect(),
                ),
                c("Fit Text to Path", "type.fitTextToPath"),
                c("Break Path Text Apart", "type.breakPathText"),
                c("Dynamic Text", "type.dynamicText"),
                sub(
                    "Dynamic Text Presets",
                    vec![
                        cp("Circle", "type.dynamicTextPreset", json!({"preset": "circle"})),
                        cp("Arch", "type.dynamicTextPreset", json!({"preset": "arch"})),
                        cp("Bow", "type.dynamicTextPreset", json!({"preset": "bow"})),
                    ],
                ),
                sub(
                    "Threaded Text",
                    vec![
                        c("Create", "text.thread.create"),
                        c("Release Selection", "text.thread.releaseSelection"),
                        c("Remove Threading", "text.thread.remove"),
                    ],
                ),
                c("Fit Headline", "text.fitHeadline"),
                Sep,
                c("Create Font…", "type.createFont"),
                c("Add Selection as Characters…", crate::font_studio::add_art::CMD),
                c("Find Font…", "type.findFont"),
                c("Compare Fonts…", crate::dialogs::compare_fonts::CMD),
                c("Add Font Files…", "type.addSessionFonts").platforms(Platforms::WEB),
                c("Composite Fonts…", crate::dialogs::composite_fonts::COMMAND),
                c("Kinsoku Shori Settings…", crate::dialogs::kinsoku_sets::COMMAND),
                c("Mojikumi Settings…", crate::dialogs::mojikumi_sets::COMMAND),
                sub(
                    "Change Case",
                    crate::keymap::CHANGE_CASES.iter().map(|&(label, case)| cp(label, "type.changeCase", json!({ "case": case }))).collect(),
                ),
                c("Smart Punctuation…", "type.smartPunctuation"),
                sub(
                    "Bullets and Numbering",
                    vec![
                        c("Apply Bullets", "type.applyBullets"),
                        c("Apply Numbers", "type.applyNumbers"),
                        c("Convert to Text", "type.convertListToText"),
                    ],
                ),
                Sep,
                c("Create Outlines", "type.createOutlines"),
                c("Retype", "ui.retype"),
                c("Retype to Editable Text", "type.retype"),
                c("Scale Text Attributes", "type.scaleTextAttributes"),
                c("Optical Margin Alignment", "type.opticalMarginAlignment"),
                Sep,
                c("Fill with Placeholder Text", "type.fillPlaceholder"),
                c("Insert Inline Symbol", "text.insertInline"),
                Sep,
                c("Show Hidden Characters", "type.hiddenCharacters"),
                sub("Type Orientation", vec![c("Horizontal", "type.orientation.horizontal"), c("Vertical", "type.orientation.vertical")]),
            ],
        ),
        ("Select", {
            let mut v = vec![
                c("All", "select.all"),
                c("All on Active Artboard", "select.allOnArtboard"),
                c("Deselect", "select.none"),
                c("Reselect", "select.reselect"),
                Sep,
                c("Inverse", "select.inverse"),
                Sep,
                c("Next Object Above", "select.nextAbove"),
                c("Next Object Below", "select.nextBelow"),
                Sep,
                sub(
                    "Same",
                    vec![
                        c("Appearance", "select.same.appearance"),
                        c("Appearance Attribute", "select.same.appearanceAttribute"),
                        c("Blending Mode", "select.same.blendingMode"),
                        c("Fill & Stroke", "select.same.fillAndStroke"),
                        c("Fill Color", "select.same.fillColor"),
                        c("Opacity", "select.same.opacity"),
                        c("Stroke Color", "select.same.strokeColor"),
                        c("Stroke Weight", "select.same.strokeWeight"),
                        c("Graphic Style", "select.same.graphicStyle"),
                        c("Shape", "select.same.shapeType"),
                        c("Symbol Instance", "select.same.symbolInstance"),
                        c("Link Block Series", "select.same.linkBlockSeries"),
                        Sep,
                        c("Font Family", "select.same.fontFamily"),
                        c("Font Family & Style", "select.same.fontFamilyStyle"),
                        c("Font Family, Style & Size", "select.same.fontFamilyStyleSize"),
                        c("Font Size", "select.same.fontSize"),
                        c("Text Fill Color", "select.same.textFillColor"),
                        c("Text Stroke Color", "select.same.textStrokeColor"),
                        c("Text Fill & Stroke Color", "select.same.textFillAndStrokeColor"),
                    ],
                ),
                sub(
                    "Object",
                    vec![
                        c("All on Same Layers", "select.object.allOnSameLayers"),
                        c("Direction Handles", "select.object.directionHandles"),
                        Sep,
                        c("Brush Strokes", "select.object.brushStrokes"),
                        c("Bristle Brush Strokes", "select.object.bristleBrushStrokes"),
                        c("Clipping Masks", "select.object.clippingMasks"),
                        c("Slices", "select.object.slices"),
                        c("Stray Points", "select.object.strayPoints"),
                        cp("Hairline Slivers…", "select.object.hairlineSlivers", json!({"width": vectorcraft_engine::HAIRLINE_SLIVER_WIDTH})),
                        c("Open Paths", "select.object.openPaths"),
                        c("Not Aligned to Pixel Grid", "select.object.notAlignedToPixelGrid"),
                        Sep,
                        c("All Text Objects", "select.object.textObjects"),
                        c("Point Text Objects", "select.object.pointText"),
                        c("Area Text Objects", "select.object.areaText"),
                    ],
                ),
                c("Start Global Edit", "select.globalEdit"),
                Sep,
                c("Save Selection…", "select.save"),
                c("Update Selection", "select.update"),
                c("Edit Selection…", "select.editSaved"),
                Sep,
            ];
            v.extend(SAVED_SELECTION_IDS.iter().map(|id| c("Saved Selection", id)));
            v
        }),
        ("Effect", effect_menu(&listed.svg_filters)),
        ("View", {
            let mut v = vec![
                c("Outline", "view.outline"),
                c("Overprint Preview", "view.overprintPreview"),
                c("Pixel Preview", "view.pixelPreview"),
                c("Trim View", "view.trimView"),
                c("Presentation Mode", "view.presentation"),
                sub(
                    "Screen Mode",
                    vec![
                        cp("Normal Screen Mode", "view.screenMode", json!({"mode": 0})),
                        cp("Full Screen Mode with Menu Bar", "view.screenMode", json!({"mode": 1})),
                        cp("Full Screen Mode", "view.screenMode", json!({"mode": 2})),
                    ],
                ),
                Sep,
                sub("Proof Setup", {
                    let mut v = vec![
                        cp("Working CMYK", "view.proofSetup", json!({"target": "workingCmyk", "proof": true})),
                        cp("Legacy Macintosh RGB (Gamma 1.8)", "view.proofSetup", json!({"target": "legacyMacRgb", "proof": true})),
                        cp("Internet Standard RGB (sRGB)", "view.proofSetup", json!({"target": "srgb", "proof": true})),
                        cp("Monitor RGB", "view.proofSetup", json!({"target": "monitorRgb", "proof": true})),
                        cp("Color blindness – Protanopia-type", "view.proofSetup", json!({"target": "protanopia", "proof": true})),
                        cp("Color blindness – Deuteranopia-type", "view.proofSetup", json!({"target": "deuteranopia", "proof": true})),
                        cp("Color blindness – Tritanopia-type", "view.proofSetup", json!({"target": "tritanopia", "proof": true})),
                        c("Customize…", "ui.proofSetupDialog"),
                    ];
                    // The setups saved in the Proof Setups folder.
                    let saved = crate::dialogs::proof_setup::saved_items();
                    if !saved.is_empty() {
                        v.push(Sep);
                        v.extend(saved);
                    }
                    v
                }),
                c("Proof Colors", "view.proofColors"),
                Sep,
                c("Zoom In", "view.zoomIn"),
                c("Zoom Out", "view.zoomOut"),
                c("Fit Artboard in Window", "view.fitArtboard"),
                c("Fit All in Window", "view.fitAll"),
                c("Actual Size", "view.actualSize"),
                Sep,
                sub("Rotate View", crate::state::ROTATE_VIEW_ANGLES.iter().map(|(l, a)| cp(l, "view.rotate", json!({ "angle": a }))).collect()),
                c("Rotate View to Selection", "view.rotateToSelection"),
                c("Reset Rotate View", "view.rotateReset"),
                Sep,
                c("Hide Edges", "view.edges"),
                c("Hide Artboards", "view.artboards"),
                c("Show Print Tiling", "view.printTiling"),
                c("Hide Slices", "view.slices.hide"),
                c("Lock Slices", "view.slices.lock"),
                c("Hide Template", "view.template"),
                Sep,
                sub(
                    "Rulers",
                    vec![
                        c("Show Rulers", "view.rulers"),
                        c("Change to Global Rulers", "view.globalRulers"),
                        c("Show Video Rulers", "view.videoRulers"),
                    ],
                ),
                c("Hide Bounding Box", "view.boundingBox"),
                c("Keep Bounding Box Square to the Page", "view.boundingBoxStaysSquare"),
                c("Show Transparency Grid", "view.transparencyGrid"),
                c("Show Missing Links", "view.showMissingLinks"),
                c("Hide Text Threads", "view.textThreads"),
                c("Hide Gradient Annotator", "view.gradientAnnotator"),
                c("Hide Corner Widget", "view.cornerWidget"),
                c("Show Live Paint Gaps", "view.livePaintGaps"),
                c("Show Curvature Comb", "view.curvatureComb"),
                c("Show Font Metric Guides", "view.fontMetricGuides"),
                Sep,
                sub(
                    "Guides",
                    vec![
                        c("Hide Guides", "view.guides"),
                        c("Lock Guides", "view.guides.lock"),
                        c("Make Guides", "view.guides.make"),
                        c("Release Guides", "view.guides.release"),
                        c("Clear Guides", "view.guides.clear"),
                    ],
                ),
                sub("Smart Guides", super::smart_guides::menu_items()),
                sub(
                    "Perspective Grid",
                    vec![
                        c("Show Grid", "perspective.grid.show"),
                        c("Show Rulers", "perspective.grid.rulers"),
                        c("Snap to Grid", "perspective.grid.snap"),
                        c("Lock Grid", "perspective.grid.lock"),
                        c("Lock Station Point", "perspective.grid.lockStation"),
                        Sep,
                        c("Define Grid…", "ui.perspectiveGridDialog"),
                        sub("One Point Perspective", crate::dialogs::perspective_presets::menu(1, PERSPECTIVE_SLOTS[0])),
                        sub("Two Point Perspective", crate::dialogs::perspective_presets::menu(2, PERSPECTIVE_SLOTS[1])),
                        sub("Three Point Perspective", crate::dialogs::perspective_presets::menu(3, PERSPECTIVE_SLOTS[2])),
                        Sep,
                        c("Save Grid as Preset…", "ui.savePerspectivePreset"),
                    ],
                ),
                c("Show Grid", "view.grid"),
                c("Snap to Grid", "view.snapToGrid"),
                c("Snap to Pixel", "view.snapToPixel"),
                c("Snap to Point", "view.snapToPoint"),
                c("Snap to Glyph", "view.snapToGlyph"),
                sub("Snapping", {
                    use super::smart_guides::{Group, SCOPE_HEADING, rows};
                    let mut snapping: Vec<Node> = rows(Group::Allow).collect();
                    snapping.extend([
                        Sep,
                        c("Snap to Point", "view.snapToPoint"),
                        c("Snap to Grid", "view.snapToGrid"),
                        c("Snap to Pixel", "view.snapToPixel"),
                        c("Snap to Glyph", "view.snapToGlyph"),
                        Sep,
                        super::heading(SCOPE_HEADING),
                    ]);
                    snapping.extend(rows(Group::Scope));
                    snapping.extend([
                        Sep,
                        sub("Presets", super::snapping_presets::menu_items()),
                        c("Pixel Snapping Options…", "view.snapToPixel.options"),
                        c("Snap to Glyph Options…", "view.snapToGlyph.options"),
                    ]);
                    snapping
                }),
                Sep,
                c("New View…", "view.saved.new"),
                c("Edit Views…", "view.saved.edit"),
                Sep,
            ];
            v.extend(SAVED_VIEW_IDS.iter().map(|id| c("Saved View", id)));
            v
        }),
        ("Window", {
            let mut window_items = vec![
                c("New Window", "window.newWindow"),
                sub("Arrange", {
                    let mut arrange = vec![c("Cascade", "window.arrange.cascade")];
                    arrange.extend(tile_items());
                    arrange.extend([
                        c("Float in Window", "window.arrange.floatInWindow"),
                        c("Float All in Windows", "window.arrange.floatAllInWindows"),
                        c("Consolidate All Windows", "window.arrange.consolidateAllWindows"),
                    ]);
                    arrange
                }),
                sub("Workspace", crate::workspaces::menu_items(&listed.workspaces)),
                Sep,
            ];
            if listed.application_frame {
                window_items.extend([c("Application Frame", crate::application_frame::FRAME), c("Application Bar", crate::application_frame::BAR)]);
            }
            window_items.extend([
                c("Control", "window.control"),
                c("Document Bar", "window.documentBar"),
                c("Status Bar", "window.statusBar"),
                c("Help Bar", "window.helpBar"),
                c("Contextual Task Bar", "window.taskBar"),
                c("Quick Pen Toolbar", "window.quickPenToolbar"),
                c("Tools", "window.toolbar"),
                sub("Toolbars", crate::custom_toolbars::menu_items(&listed.toolbars)),
                Sep,
            ]);
            let lang = crate::i18n::current();
            let mut panels = vec![
                panel("3D and Materials", crate::panels::three_d::ID),
                panel("Actions", "actions"),
                panel("Align", "align"),
                panel("Appearance", "appearance"),
                panel("Artboards", "artboards"),
                panel("Asset Export", crate::panels::asset_export::ID),
                panel("Attributes", "attributes"),
                panel("Blend", crate::panels::blend::ID),
                panel("Brushes", "brushes"),
                panel("Color", "color"),
                panel("Color Guide", "colorGuide"),
                panel("Color Themes", "colorThemes"),
                panel("Color Wheel", crate::panels::color_wheel::ID),
                panel("Concept to Vector", crate::panels::concept_vector::ID),
                panel("CSS Properties", crate::panels::css_properties::ID),
                panel("Document Info", "docInfo"),
                panel("Flattener Preview", crate::panels::flattener_preview::ID),
                panel("Gradient", "gradient"),
                panel("Graphic Styles", "graphicStyles"),
                panel("History", "history"),
                panel("Image Trace", "imageTrace"),
                panel("Info", "info"),
                panel("Layers", "layers"),
                cp("Learn", "window.learn", json!({})),
                panel("Libraries", "libraries"),
                panel("Links", crate::panels::links::ID),
                panel("Magic Wand", "magicWand"),
                panel("Mockup", crate::panels::mockup::ID),
                panel("Navigator", "navigator"),
                panel("Path Length", crate::panels::path_length::ID),
                panel("Pathfinder", "pathfinder"),
                panel("Pattern Options", "patternOptions"),
                panel("Properties", "properties"),
                panel("Quick Actions", crate::panels::properties::QUICK_ACTIONS_ID),
                panel("Production Preflight", crate::panels::preflight::ID),
                panel("Repeater", crate::panels::repeater::ID),
                panel("Retype", crate::panels::retype::ID),
                panel("Script Console", crate::panels::script_console::ID),
                panel("Separations Preview", "separations"),
                panel("Stroke", "stroke"),
                panel("SVG Interactivity", crate::panels::svg_interactivity::ID),
                panel("SVG Source", crate::panels::svg_source::ID),
                panel("Swatch Strip", crate::panels::swatch_strip::ID),
                panel("Swatches", "swatches"),
                panel("Symbols", "symbols"),
                panel("Transform", "transform"),
                panel("Transparency", "transparency"),
                sub("Type", {
                    let mut type_items = vec![
                        panel("Character", "character"),
                        panel("Character Styles", "charStyles"),
                        panel("Glyphs", "glyphs"),
                        panel("OpenType", "openType"),
                        panel("Paragraph", "paragraph"),
                        panel("Paragraph Styles", "paraStyles"),
                        panel("Tabs", "tabs"),
                    ];
                    sort_by_localized_label(&mut type_items, lang);
                    type_items
                }),
                panel("Variables", crate::panels::variables::ID),
            ];
            // The web build has no font store to install into.
            #[cfg(not(target_arch = "wasm32"))]
            panels.push(panel("Fonts", crate::panels::FONTS_ID));
            // The web build keeps no ArtCraft sign-in.
            #[cfg(not(target_arch = "wasm32"))]
            panels.push(panel("ArtCraft Library", crate::panels::ARTCRAFT_LIBRARY_ID));
            if !listed.hide_generate_image {
                panels.push(panel("Generate Image", crate::artcraft_generate::ID));
            }
            sort_by_localized_label(&mut panels, lang);
            window_items.extend(panels);
            window_items.push(Sep);
            let mut lib_items = vec![
                sub("Brush Libraries", crate::panels::brushes::window_menu()),
                sub("Graphic Style Libraries", crate::panels::graphic_styles::window_menu()),
                sub("Swatch Libraries", crate::panels::swatches::window_menu()),
                sub("Symbol Libraries", crate::panels::symbols::window_menu()),
            ];
            sort_by_localized_label(&mut lib_items, lang);
            window_items.extend(lib_items);
            window_items.push(Sep);
            window_items.push(sub("Plug-ins", crate::panels::plugin_panel::window_menu()));
            window_items
        }),
        (
            "Help",
            vec![
                c("Search Commands…", "help.commandPalette"),
                Sep,
                c("Join Our Discord", "help.discord"),
                c("ArtCraft Website", "help.website"),
                c("VectorCraft on getartcraft.com", "help.appPage"),
                c("VectorCraft on GitHub", "help.github"),
                Sep,
                c("VectorCraft Help…", "help.discover"),
                c("Safe Mode…", "help.safeMode"),
                c("Copy Troubleshooting Info", "help.copyTroubleshootingInfo"),
                Sep,
                c("Check for Updates…", "help.checkForUpdates"),
                c("About VectorCraft", "help.about").role(ItemRole::About).platforms(not_mac()),
            ],
        ),
    ]
}

/// Object → Transform (also in the canvas context menu).
pub(super) fn transform_items() -> Vec<Node> {
    vec![
        c("Transform Again", "object.transformAgain"),
        Sep,
        c("Move…", "object.move"),
        c("Rotate…", "object.rotate"),
        c("Reflect…", "object.reflect"),
        c("Scale…", "object.scale"),
        c("Shear…", "object.shear"),
        Sep,
        c("Transform Each…", "object.transformEach"),
        c("Step and Repeat…", "object.stepAndRepeat"),
        Sep,
        c("Reset Bounding Box", "object.resetBoundingBox"),
        cp("Rotate Bounding Box…", "object.rotateBoundingBox", json!({"angle": 0})),
    ]
}

/// Window → Arrange's Tile layouts, one `window.arrange.tile` `layout` each.
fn tile_items() -> Vec<Node> {
    vec![
        c("Tile", "window.arrange.tile"),
        cp("Tile All Vertically", "window.arrange.tile", json!({"layout": "vertical"})),
        cp("Tile All Horizontally", "window.arrange.tile", json!({"layout": "horizontal"})),
        cp("2-Up Layout", "window.arrange.tile", json!({"layout": "2up"})),
        cp("3-Up Layout", "window.arrange.tile", json!({"layout": "3up"})),
        cp("4-Up Layout", "window.arrange.tile", json!({"layout": "4up"})),
        cp("6-Up Layout", "window.arrange.tile", json!({"layout": "6up"})),
    ]
}

/// Object → Arrange (also in the canvas context menu).
pub(super) fn arrange_items() -> Vec<Node> {
    vec![
        c("Bring to Front", "object.arrange.bringToFront"),
        c("Bring Forward", "object.arrange.bringForward"),
        c("Send Backward", "object.arrange.sendBackward"),
        c("Send to Back", "object.arrange.sendToBack"),
        Sep,
        c("Send to Current Layer", "object.arrange.sendToCurrentLayer"),
    ]
}

/// Sort menu items alphabetically by their display label in `lang`, folding Latin accents so
/// panels and submenus appear in the expected alphabetical order in every interface language (#4143).
fn sort_by_localized_label(items: &mut [Node], lang: crate::i18n::Lang) {
    items.sort_by_cached_key(|node| {
        let (shown, english) = match node {
            Node::Item(it) => (crate::i18n::tr_id(lang, &it.command.id, &it.label), it.label.as_str()),
            Node::Submenu { label, .. } | Node::Heading(label) => (crate::i18n::tr(lang, label), label.as_str()),
            _ => ("", ""),
        };
        (crate::i18n::name_sort_key(shown), english.to_string())
    });
}

/// The platforms with no application menu: the items the Mac layout moves there (About, Settings)
/// are tagged for these in their own menus, and their Mac twins live in [`app_menu`].
fn not_mac() -> Platforms {
    Platforms::WINDOWS | Platforms::LINUX | Platforms::WEB
}

/// The application menu, shown on macOS only: About and Discord, and the Settings pages, Language
/// and Appearance the Mac layout places by their roles.
fn app_menu() -> Vec<Node> {
    let settings: Vec<Node> = vectorcraft_engine::cmd::prefscmds::PREF_CATEGORIES
        .iter()
        // Only the first page carries Preferences' shortcut, which the menus' model gives it from the keymap.
        .map(|page| {
            Node::Item(
                Item::new(CommandRef::with_params("edit.preferences", json!({ "category": page })), format!("{page}…")).role(ItemRole::Settings),
            )
        })
        .collect();
    let mut language = vec![cp("Automatic", "app.language", json!({ "lang": "auto" })), Sep];
    language.extend(crate::i18n::Lang::for_picker().into_iter().map(|l| super::named(l.name(), "app.language", json!({ "lang": l.code() }))));
    let appearance: Vec<Node> =
        crate::theme::Brightness::ALL.iter().map(|b| cp(b.label(), "window.brightness", json!({ "brightness": b.id() }))).collect();
    let mac = Platforms::MAC;
    vec![
        c("About VectorCraft", "help.about").role(ItemRole::About).platforms(mac),
        c("Join Our Discord", "help.discord").platforms(mac),
        sub("Settings", settings).role(ItemRole::Settings).platforms(mac),
        sub("Language", language).role(ItemRole::Language).platforms(mac),
        sub("Appearance", appearance).role(ItemRole::Appearance).platforms(mac),
    ]
}
