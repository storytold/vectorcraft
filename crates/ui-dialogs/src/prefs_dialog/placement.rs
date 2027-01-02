//! Where the Preferences window shows each setting: its page, its titled section on that page and its place in the
//! section ([`PREF_PLACEMENT`]). Only the window reads it. A preference's `category` ([`PREF_SPECS`]) stays what
//! `prefs.list` reports and `prefs.reset {category}` resets, so a setting shown on another page keeps its category.
//! The window's Reset Section resets the settings its page shows.
//!
//! [`PREF_SPECS`]: vectorcraft_engine::cmd::prefscmds::PREF_SPECS

/// A titled section of a page: its English title ("" for none) and its rows' keys, top to bottom.
pub struct Section {
    /// The title in English, or "" for none.
    pub title: &'static str,
    /// The keys of the rows, top to bottom.
    pub keys: &'static [&'static str],
}

/// A page of the window: its id, the English category it is named after, and its sections, top to bottom.
pub struct Page {
    /// The page's id.
    pub id: &'static str,
    /// The sections, top to bottom.
    pub sections: &'static [Section],
}

impl Page {
    /// Every row key of the page, in order.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.sections.iter().flat_map(|s| s.keys.iter().copied())
    }
}

/// The row key of General › Preferences File's Export, Import and Reset All buttons.
pub const PREFS_FILE_KEY: &str = "prefsFile";

const fn section(title: &'static str, keys: &'static [&'static str]) -> Section {
    Section { title, keys }
}

/// The window's preference pages in the order of the categories, each setting on exactly one of them. Rows that are
/// not preferences: `__smartGuides`, `__snapToGrid` and `__taskBar` (the UI-only rows), `prefsFile`,
/// `resetWarningDialogs`, `scriptAccess`, `editOriginal`, `transparencyGridPreview`, `renderThreadsAutomatic` and the
/// rows that open an options dialog (`open…Options`).
pub const PREF_PLACEMENT: &[Page] = &[
    Page {
        id: "General",
        sections: &[
            section("Preferences File", &[PREFS_FILE_KEY, "resetWarningDialogs"]),
            section("Increments", &["keyboardIncrement", "constrainAngle", "cornerRadius", "pasteOffset"]),
            section(
                "Drawing and Editing Paths",
                &["disableAutoAddDelete", "interpolateControlPoints", "deleteKeepsPathsJoined", "doubleClickAddsAnchorPoints"],
            ),
            section(
                "Objects and Transform",
                &[
                    "usePreviewBounds",
                    "alignOpticalCenters",
                    "alignOutsideEdges",
                    "alignPushTogether",
                    "transformPatternTiles",
                    "scaleCorners",
                    "scaleStrokes",
                    "scaleSymbolArtStrokes",
                    "trimInnerStrokeLobes",
                    "transformAgainFollowsHistory",
                    "doubleClickToIsolate",
                    "showClippedArtInIsolation",
                    "isolateActiveLayerWhenNothingSelected",
                    "ungroupKeepsClippingMasks",
                    "openEyedropperOptions",
                    "openPathfinderOptions",
                ],
            ),
            section("New Document", &["newDocumentClipboardPreset"]),
            section("Crop Marks", &["japaneseCropMarks"]),
            section("Gradients", &["showContourGradient"]),
            section("Repeat", &["radialRepeatCenterHandle", "repeatOptionsOnMake", "repeaterLastSettings", "repeaterReleaseSelectsShapes"]),
            section(
                "Artboards",
                &[
                    "fadeRegionOutsideArtboard",
                    "artboardUpdateWhileDragging",
                    "convertToArtboardsOffset",
                    "moveLockedWithArtboard",
                    "artboardsPanelSelectsTool",
                ],
            ),
            section(
                "Display",
                &[
                    "antiAliasedArtwork",
                    "usePreciseCursors",
                    "displayPrintSize",
                    "boundingBoxWhileMovingAndDrawing",
                    "boundingBoxStaysSquare",
                    "wholeInkPercents",
                    "showSelectionCountInControlBar",
                    "showToolTips",
                    "showToolCards",
                    "searchFindsSettings",
                    "showHomeScreen",
                ],
            ),
            section(
                "Mouse, Trackpad and Keyboard",
                &[
                    "zoomWithMouseWheel",
                    "ctrlWheelScrollsSideways",
                    "trackpadRotateView",
                    "rotatedViewCrossGuide",
                    "panWithSpaceWithoutClick",
                    "scrubNumericFields",
                    "altSelectsMenuBar",
                    "escapeDeselects",
                    "holdToolKeys",
                    "holdShortcuts",
                    "keyHoldDelay",
                ],
            ),
            section("Scripts", &["showExternalScriptWarning", "runStartupScripts", "scriptAccess"]),
            section("Appearance Panel", &["newArtBasic"]),
            section(
                "Transform Panel",
                &["constrainProportions", "singleCornerRadius", "transformPanelPatterns", "useRegistrationPointForSymbol", "showOnShapeCreation"],
            ),
            section("Action Studio", &["actionStudioAutoRecord"]),
        ],
    },
    Page {
        id: "Selection & Anchor Display",
        sections: &[
            section(
                "Selection",
                &[
                    "selectionTolerance",
                    "marqueeSelection",
                    "objectSelectionByPathOnly",
                    "selectBlendsAndEnvelopesByArt",
                    "selectInsideUnfilledShapes",
                    "selectNewlyDrawnObjects",
                    "selectWidthEditedPaths",
                    "highlightSimilarObjects",
                    "snapToPointTolerance",
                    "ctrlClickSelectsBehind",
                    "keepDrawingToolDuringSelectionHold",
                    "zoomToSelection",
                    "arrowKeysNudgeAfterLayersClick",
                    "reshapeKeepsHandleAngles",
                    "reshapeBendsNearPointer",
                    "cmdDragScalesHandles",
                    "arrowKeysMoveHandles",
                    "altDragKeepsCopy",
                    "reflectDragDrawsAxis",
                    "selectSameTintPercent",
                ],
            ),
            section(
                "Anchor Points, Handles, and Bounding Box Display",
                &[
                    "anchorSize",
                    "handleStyle",
                    "highlightAnchorsOnHover",
                    "highlightNearestScissorsCut",
                    "showHandlesMultipleAnchors",
                    "hideAnchorsWithSelectionAndShapeTools",
                    "markPathStart",
                    "hideCornerWidgetAbove",
                ],
            ),
            section("Enable Rubber Band For", &["penRubberBand", "curvatureRubberBand"]),
        ],
    },
    Page {
        id: "Type",
        sections: &[
            section("Increments", &["typeSizeIncrement", "trackingIncrement", "baselineShiftIncrement"]),
            section(
                "Type Objects",
                &["typeSelectionByPathOnly", "autoSizeAreaType", "keepPointTypeInPlace", "placeholderText", "typedLists", "overrideCharColor"],
            ),
            section(
                "Fonts",
                &[
                    "fontNamesInEnglish",
                    "fontPreview",
                    "fontPreviewSize",
                    "fontSamplesOnWhite",
                    "recentFontsCount",
                    "fontsFolder",
                    "loadDocumentFonts",
                ],
            ),
            section("Glyphs", &["missingGlyphProtection", "showCharacterAlternates"]),
            section("Text Highlights", &["highlightAlternateGlyphs", "highlightSubstitutedFonts", "invertTextSelection"]),
            section("Language Options", &["showEastAsianOptions", "warichuPreview", "showIndicOptions"]),
            section("Align to Glyph Bounds", &["alignGlyphBoundsPoint", "alignGlyphBoundsArea", "typeGlyphBounds"]),
        ],
    },
    Page {
        id: "Units",
        sections: &[
            section("Units", &["unitsGeneral", "unitsStroke", "unitsType", "unitsAsianType"]),
            section("Options", &["numbersWithoutUnitsArePoints", "transformUnitSteps", "sizeUnitMenu", "dimensionOptionsPerDocument"]),
            section("Object Identification", &["identifyObjectsBy"]),
        ],
    },
    Page {
        id: "Guides & Grid",
        sections: &[
            section("Guides", &["guideColor", "guideStyle", "lockGuidesByDefault", "cmdRulerDragArtboardGuides"]),
            section(
                "Grid",
                &[
                    "__snapToGrid",
                    "forceSnapToGrid",
                    "preferSnapTargetsOverGrid",
                    "snapKeyboardNudgesToGrid",
                    "gridColor",
                    "gridStyle",
                    "gridlineEvery",
                    "gridSubdivisions",
                    "gridsInBack",
                    "showPixelGrid",
                ],
            ),
            section("Pattern Editing", &["patternTileEdgeColor"]),
            section("Perspective Grid", &["openPerspectiveGridOptions"]),
            section(
                "Transparency Grid",
                &[
                    "transparencyGridByDefault",
                    "transparencyGridOverride",
                    "transparencyGridSize",
                    "transparencyGridColor1",
                    "transparencyGridColor2",
                    "transparencyGridPreview",
                ],
            ),
        ],
    },
    Page {
        id: "Smart Guides",
        sections: &[
            section("", &["__smartGuides"]),
            section(
                "Guides",
                &[
                    "alignmentGuides",
                    "transformToolsGuides",
                    "spacingGuides",
                    "drawingSpacingGuides",
                    "distanceGuides",
                    "constructionGuides",
                    "constructionAngles",
                    "typePathAngleTicks",
                    "rotationAngleTicks",
                    "rotationCtrlAxisLock",
                    "rotationTickStep",
                    "rotationShiftStep",
                    "rotationLevelGuides",
                ],
            ),
            section("Highlights and Labels", &["smartGuideColor", "objectHighlighting", "anchorPathLabels", "measurementLabels"]),
            section(
                "Snapping",
                &[
                    "allowSnapping",
                    "snapToLastLocation",
                    "snapMovedNearest",
                    "snappingTolerance",
                    "snapTangent",
                    "snapMovedTangent",
                    "snapPerpendicular",
                    "snapToSlices",
                    "snapActiveArtboardOnly",
                    "snapIsolatedGroupOnly",
                    "openPixelSnapOptions",
                    "openGlyphSnapOptions",
                ],
            ),
        ],
    },
    Page { id: "Slices", sections: &[section("", &["showSliceNumbers", "sliceLineColor"])] },
    Page { id: "Hyphenation", sections: &[section("", &["hyphenationLanguage", "hyphenationExceptions"])] },
    Page {
        id: "Plug-ins & Scratch Disks",
        sections: &[
            section("Plug-ins", &["pluginsFolder", "pluginInstructionBudget", "pluginZipArchives"]),
            section("Scratch Disks", &["scratchPrimary", "scratchSecondary"]),
        ],
    },
    Page {
        id: "User Interface",
        sections: &[
            section("Appearance", &["uiBrightness", "uiColorScheme", "uiContrast", "uiAccent"]),
            section("Canvas", &["canvasColor", "showArtboardShadows", "monitorProfileDisplay", "smoothBitmaps", "antiAliasedBitmaps"]),
            section(
                "Panels and Tools",
                &[
                    "panelDividers",
                    "underlinePanelLabels",
                    "autoCollapseIconPanels",
                    "toolGroupLabels",
                    "toolStripsInRow",
                    "addToolSubmenus",
                    "uiToolIcons",
                    "toolIconSize",
                    "__taskBar",
                    "taskBarPaintPopover",
                    "hideStatusBarSnapping",
                    "showStatusBarTimings",
                    "hidePropertiesSnapOptions",
                ],
            ),
            section("Menus", &["menuToggleCheckmarks", "windowPanelsInOneList"]),
            section("Document Tabs", &["openDocumentsAsTabs", "largeTabs", "compactTabs", "regularWidthTabTitles"]),
            section("Window", &[super::controls::TITLE_BAR_KEY, "systemTitleBar", "appTitleBar", "linuxDisplayServer"]),
            section("UI Scaling", &["uiScaling", "scaleCursorWithUi"]),
            section("Language", &["interfaceLanguage", "uiDirection"]),
        ],
    },
    Page {
        id: "Performance",
        sections: &[
            section("GPU Performance", &["gpuPerformance", "animatedZoom", "gpuPreference"]),
            section("Drawing", &["lowLatencyDrawing", "realTimeDrawing", super::controls::AUTO_THREADS_KEY, "renderThreads"]),
            section("Memory", &["historyStates"]),
        ],
    },
    Page {
        id: "File Handling",
        sections: &[
            section(
                "Saving",
                &[
                    "backgroundSave",
                    "backgroundExport",
                    "exportAsRasterOptions",
                    "warnTypeOverArtboardEdge",
                    "useCompression",
                    "hostSaveInPlace",
                    "saveToFileAutomatically",
                    "saveToFileInterval",
                ],
            ),
            section("Data Recovery", &["autosaveRecovery", "autosaveInterval", "recoveryFolder", "recoveryOffForComplex"]),
            section(
                "Opening Files",
                &["recentFilesCount", "appendConverted", "svgImportStandardSizing", "pdfImportEmbeddedFonts", "pdfTextAs", "pdfTextAsForAi"],
            ),
            section("Links", &["lowResProxyEps", "updateLinks", "editOriginalSystemDefaults", "editOriginal"]),
            section("Folders", &["templatesFolder"]),
            section("File Explorer", &["explorerAppIcon"]),
        ],
    },
    Page {
        id: "Clipboard Handling",
        sections: &[section("On Copy", &["copyAsSvg", "copyAsPdf", "copyAicb", "aicbMode"]), section("On Paste", &["pasteTextFormatting"])],
    },
    Page { id: "Appearance of Black", sections: &[section("", &["blackOnScreen", "blackOutput"])] },
    Page { id: "Devices", sections: &[section("", &["touchWorkspace", "touchGestures"])] },
];

/// Other words people search for a setting by, in English.
const SYNONYMS: &[(&str, &str)] = &[
    ("doubleClickToIsolate", "double click"),
    ("isolateActiveLayerWhenNothingSelected", "isolation isolate active layer selection"),
    (super::controls::TITLE_BAR_KEY, "systemTitleBar appTitleBar window frame decorations buttons"),
    ("linuxDisplayServer", "Wayland X11 XWayland"),
    ("explorerAppIcon", "thumbnail preview Windows"),
    ("historyStates", "undo redo memory"),
    ("snapToPointTolerance", "snap snapping"),
    ("snapToLastLocation", "snap"),
    ("snapMovedNearest", "snapping anchor edge"),
    ("snappingTolerance", "snap"),
    ("snapTangent", "snap"),
    ("snapMovedTangent", "snapping touch circle curve"),
    ("snapPerpendicular", "snap"),
    ("forceSnapToGrid", "snap"),
    ("snapActiveArtboardOnly", "snap snapping"),
    ("snapIsolatedGroupOnly", "snap snapping"),
    ("__snapToGrid", "snapping"),
    ("autosaveRecovery", "autosave crash"),
    ("autosaveInterval", "autosave"),
    ("recoveryFolder", "autosave"),
    ("recoveryOffForComplex", "autosave"),
    ("saveToFileAutomatically", "autosave"),
    ("saveToFileInterval", "autosave"),
    ("uiBrightness", "theme dark light"),
    ("uiColorScheme", "theme"),
    ("panelDividers", "separator line section"),
    ("underlinePanelLabels", "link Control bar Stroke Opacity Style"),
    ("renderThreads", "CPU cores"),
    (super::controls::AUTO_THREADS_KEY, "CPU cores"),
    ("interfaceLanguage", "locale"),
];

/// The page `id`.
pub fn page(id: &str) -> Option<&'static Page> {
    PREF_PLACEMENT.iter().find(|p| p.id == id)
}

/// The page and section that show the row `key`.
pub fn place(key: &str) -> Option<(&'static Page, &'static Section)> {
    PREF_PLACEMENT.iter().find_map(|p| p.sections.iter().find(|s| s.keys.contains(&key)).map(|s| (p, s)))
}

/// The other words people search for the row `key` by ("" for none).
pub fn synonyms(key: &str) -> &'static str {
    SYNONYMS.iter().find(|s| s.0 == key).map_or("", |s| s.1)
}

/// Every section title, for the translators' list.
pub fn section_titles() -> impl Iterator<Item = &'static str> {
    PREF_PLACEMENT.iter().flat_map(|p| p.sections.iter().map(|s| s.title)).filter(|t| !t.is_empty())
}
