//! The sentence the Preferences dialog shows under its fields for the setting under the pointer,
//! or for the setting whose control has the keyboard focus, by the setting's key, in English.
//! Every sentence has a row in each complete catalog.

/// (preference key, sentence), in the order the dialog lists the settings.
pub const DESCRIPTIONS: &[(&str, &str)] = &[
    // General
    ("__taskBar", "Shows a bar of commands for the selection or tool on the canvas; it hides while you drag and in Presentation Mode."),
    ("keyboardIncrement", "How far an arrow key moves the selection; with Shift, it moves ten times as far."),
    ("constrainAngle", "The angle of the axes that arrow keys move along and that Shift holds drawing and moving to."),
    ("cornerRadius", "The corner radius the Rounded Rectangle tool draws with; changing the radius while drawing changes this value too."),
    (
        "pasteOffset",
        "How far right and down Paste moves the copy when it is given no position, as from a script; Paste in the app centers it in the view.",
    ),
    ("disableAutoAddDelete", "Stops the Pen tool from deleting the anchor you click on a selected path, or adding one where you click its segment."),
    ("usePreciseCursors", "Drawing tools show a crosshair pointer instead of their icon; Caps Lock does the same while it is on."),
    ("showToolTips", "Shows a tip when the pointer rests on a button or field that has one."),
    ("showToolCards", "Shows a card with what a toolbar tool does and what its keys do instead of its tip; it needs Show Tool Tips."),
    (
        "searchFindsSettings",
        "Search Commands also lists the settings of panels, dialogs and Preferences pages; choosing one opens the window that has it, or turns a Preferences check box on or off.",
    ),
    ("showExternalScriptWarning", "Shows a warning before a script you choose runs."),
    (
        "runStartupScripts",
        "Runs the scripts in the Startup Scripts folder when VectorCraft starts and before each script from File › Scripts; not in Safe Mode.",
    ),
    ("antiAliasedArtwork", "Smooths the edges of artwork on the canvas."),
    ("showContourGradient", "Offers a gradient type that follows the outline of the painted shape."),
    (
        "radialRepeatCenterHandle",
        "Shows a handle at the center of a radial repeat that is the only selected object; drag it to move the circle the instances sit on.",
    ),
    (
        "repeaterReleaseSelectsShapes",
        "Object › Repeat › Release selects only a Repeater's shapes and leaves its boundary unselected. When off, Release selects the boundary too, or the group that holds the shapes and the boundary.",
    ),
    (
        "selectSameTintPercent",
        "Select › Same › Fill Color, Stroke Color and Fill & Stroke match only the same tint of a global or spot swatch, not any tint of it.",
    ),
    (
        "newDocumentClipboardPreset",
        "New Document lists a Clipboard preset the size of the art you copied, opens on it, and marks the presets smaller than that art.",
    ),
    ("showHomeScreen", "Shows the Home screen when no document is open; off, the window stays empty until you click Home."),
    (
        "usePreviewBounds",
        "Includes strokes and visible effects such as shadows, glows and blurs when measuring objects for size, position and alignment. Text measured by glyph bounds excludes raster effects.",
    ),
    ("alignOpticalCenters", "Uses enclosed shapes and glyph outlines to find visual centers for Align and Distribute."),
    (
        "alignOutsideEdges",
        "Adds four Align buttons that move objects against the outside of the selection, key object or artboard, so that their edges touch it.",
    ),
    (
        "alignPushTogether",
        "Adds two buttons to the Align panel that slide objects together until their outlines touch, plus the Distribute Spacing value.",
    ),
    (
        "displayPrintSize",
        "At 100% zoom, one inch of the document fills an inch of the display, or 96 screen points where the system reports no usable display size.",
    ),
    ("doubleClickToIsolate", "Double-clicking a group, path or image with the Selection tool opens it in isolation mode."),
    ("showClippedArtInIsolation", "In isolation mode, the art that a clipping mask hides shows dimmed around the mask."),
    (
        "isolateActiveLayerWhenNothingSelected",
        "Enter Isolation Mode with nothing selected isolates the active layer, when the document has more than one layer and no isolation mode is active. When off, it asks for a selection instead.",
    ),
    ("ungroupKeepsClippingMasks", "Ungroup leaves clipping masks whole. Object › Clipping Mask › Release still removes the mask."),
    (
        "transformPatternTiles",
        "Pattern fills and strokes transform with the art, unless a transform or the Transform panel's menu chooses otherwise.",
    ),
    ("scaleCorners", "Live corner radii scale with the art, unless the scale chooses otherwise."),
    ("scaleStrokes", "Stroke weights, dashes and effect distances scale with the art, unless the scale chooses otherwise."),
    (
        "scaleSymbolArtStrokes",
        "With Scale Strokes & Effects on, scaling a symbol instance also scales the strokes in its symbol's art, for that instance only. When off, they keep their weight.",
    ),
    (
        "trimInnerStrokeLobes",
        "Where a stroke is wider than a curve is tight, the inside of the stroke stops at the center of the curve, on the canvas, in Outline Stroke and in PDF, EPS and SVG exports.",
    ),
    (
        "transformAgainFollowsHistory",
        "Undo and Redo also bring back the transformation Transform Again repeats, so it repeats the one the undo history now ends on. When off, Transform Again repeats the last transformation made.",
    ),
    ("zoomWithMouseWheel", "The mouse wheel zooms the canvas instead of scrolling it."),
    ("ctrlWheelScrollsSideways", "The mouse wheel with Cmd/Ctrl held scrolls the canvas sideways."),
    (
        "altSelectsMenuBar",
        "Alt pressed alone gives the menu bar the keyboard, and Alt with a letter opens a menu; off, F10 and clicks still do, and Alt shortcuts still run.",
    ),
    ("scrubNumericFields", "Dragging sideways on a numeric field's label changes the field's value."),
    (
        "wholeInkPercents",
        "CMYK and Gray percent fields show and take whole numbers, and a color the Color panel's CMYK sliders convert to CMYK (such as a spectrum pick or a hex value) stores whole percents. When off, they show up to two decimals.",
    ),
    (
        "showSelectionCountInControlBar",
        "When two or more objects are selected, prefixes the Control bar's object label with the number of selected objects in parentheses, and shows selected anchor point, closed path, and open path counts on hover.",
    ),
    ("trackpadRotateView", "A two-finger rotate gesture on a trackpad rotates the canvas view."),
    ("rotatedViewCrossGuide", "While you drag with the Rotate View tool, shows a red cross guide centered on the canvas."),
    ("panWithSpaceWithoutClick", "Move the pointer to pan while holding Space. When off, hold Space and drag with the primary button."),
    ("interpolateControlPoints", "When you move anchor points, each curve with one moved end keeps its shape relative to its ends."),
    ("deleteKeepsPathsJoined", "Delete removes the selected anchor points and refits the curve around each one, instead of opening the path there."),
    ("doubleClickAddsAnchorPoints", "Double-clicking a path segment with the Direct Selection tool adds an anchor point there."),
    (
        "repeatOptionsOnMake",
        "Making a repeat other than a Repeater from Object › Repeat opens Repeat Options on the new repeat. Cancel in that dialog undoes the make while it is still the last edit. When off, the repeat is made with its default options.",
    ),
    (
        "repeaterLastSettings",
        "A new Repeater starts with the settings of the Repeater you made, changed or released last. When off, it starts with the default settings.",
    ),
    (
        "holdToolKeys",
        "Tap a tool shortcut to choose the tool. Hold it to use the tool until release, then return to the previous tool. Timed Hold assignments in Edit › Keyboard Shortcuts take priority.",
    ),
    (
        "holdShortcuts",
        "Tap a key to run its usual shortcut. Hold it past the delay to run the action assigned in Edit › Keyboard Shortcuts once. A Hold assignment takes priority over temporarily switching tools.",
    ),
    ("keyHoldDelay", "How long, in seconds, a key must be held before its hold shortcut runs instead of its usual shortcut."),
    (
        "selectNewlyDrawnObjects",
        "Select what the drawing and type tools make: shapes, arcs, spirals, flares, Pencil, Paintbrush and Blob Brush strokes, Smart Connector lines, Pen and Curvature paths once you finish them, and type once you stop typing, including from a size dialog. Turn this off to keep the previous selection instead.",
    ),
    (
        "selectWidthEditedPaths",
        "Select an unselected path when the Width tool or its Width Point Edit dialog changes its variable-width stroke. Turn this off to keep the previous selection instead.",
    ),
    ("escapeDeselects", "Escape without modifier keys deselects everything when no tool, drag, mode, rotated view or full screen mode is using it."),
    ("boundingBoxWhileMovingAndDrawing", "Shows the bounding box while you move the selection or draw a shape."),
    (
        "boundingBoxStaysSquare",
        "The bounding box and its handles stay square to the page after you rotate an object, and the Shear tool acts along the page. Turn this off to see the rotated boxes again.",
    ),
    ("japaneseCropMarks", "Create Trim Marks draws Japanese-style marks instead of Roman ones."),
    ("newArtBasic", "New art takes only the fill and stroke of the selection; off, it takes the selected object's whole appearance."),
    (
        "constrainProportions",
        "Changing the width or height in the Transform panel, the Properties panel or the Control bar changes the other in proportion.",
    ),
    ("singleCornerRadius", "A live rectangle's properties show one Corner Radius field for all four corners; off, each corner has its own field."),
    (
        "transformPanelPatterns",
        "What edits in the Transform panel transform: the object, its pattern tiles or both; Default follows Transform Pattern Tiles.",
    ),
    (
        "useRegistrationPointForSymbol",
        "With one symbol instance selected, the Transform panel uses the symbol's registration point as its reference point.",
    ),
    ("showOnShapeCreation", "Drawing a rectangle, ellipse, polygon, star or line opens the Transform panel if it is closed."),
    ("fadeRegionOutsideArtboard", "Darkens the canvas outside the artboards while the Artboard tool is active."),
    (
        "artboardUpdateWhileDragging",
        "With Fade Region Outside Artboard on, the area outside the artboards stays dark while you drag with the Artboard tool.",
    ),
    (
        "convertToArtboardsOffset",
        "How far Convert to Artboards moves each edge of a new artboard out from the object's bounds; a negative value moves it in.",
    ),
    (
        "artboardsPanelSelectsTool",
        "Clicking an unlocked artboard's row in the Artboards panel also chooses the Artboard tool; off, the click only makes the artboard active.",
    ),
    ("actionStudioAutoRecord", "Starts Action Studio recording automatically when VectorCraft opens; off, recording starts paused."),
    // Type
    (
        "typeSizeIncrement",
        "The step for type size and leading: Cmd/Ctrl+Shift+. and Cmd/Ctrl+Shift+, change the size by one step, or five with Alt too; in horizontal type, Alt with the Up or Down Arrow changes the leading by one step, or five with Cmd/Ctrl.",
    ),
    (
        "trackingIncrement",
        "The step for tracking and kerning, in thousandths of an em: in horizontal type, Alt with the Left or Right Arrow changes the kerning at the caret or the tracking of the selected text by one step, or five with Cmd/Ctrl.",
    ),
    (
        "baselineShiftIncrement",
        "The step for baseline shift: in horizontal type, Alt and Shift with the Up or Down Arrow move the baseline by one step, or five with Cmd/Ctrl.",
    ),
    (
        "showEastAsianOptions",
        "Shows the options for Japanese and other East Asian type in the Character, Paragraph, OpenType and Glyphs panels, and Type › Composite Fonts.",
    ),
    (
        "warichuPreview",
        "Warichu Settings opens with Preview on, so the text shows each change as you make it. When the dialog closes, its Preview box is saved to this setting.",
    ),
    (
        "showIndicOptions",
        "Shows the options for Arabic, Hebrew and Indic type in the Character and Paragraph panels, such as paragraph direction, kashidas and digits.",
    ),
    ("typeSelectionByPathOnly", "The selection tools select type only on its baseline, its area's frame or its path, not anywhere inside its box."),
    ("fontNamesInEnglish", "Font menus list each font by its English name; off, a font that also has a name in its own language shows that name."),
    (
        "autoSizeAreaType",
        "New area type starts with Auto Size on, so a rectangular frame of horizontal type grows or shrinks in height to fit its text.",
    ),
    (
        "keepPointTypeInPlace",
        "Alignment buttons and shortcuts leave the longest line of point type where it is; off, the lines move about the point the type was placed at.",
    ),
    ("fontPreview", "Font lists and the Type › Font menu show a sample of each font beside its name."),
    (
        "fontSamplesOnWhite",
        "Font samples are drawn in dark type on white, whatever the interface's brightness; it applies only while in-menu font previews are on.",
    ),
    ("fontPreviewSize", "How tall each row is in the font lists of font fields, such as the Character panel's, and so how large each sample is."),
    ("recentFontsCount", "How many of the fonts used last, from 1 to 15, Type › Recent Fonts and the font lists show, newest first."),
    ("missingGlyphProtection", "When you change the font or font style of text, characters the new font has no glyph for keep the font they had."),
    (
        "highlightAlternateGlyphs",
        "A pink highlight on the canvas marks glyphs that OpenType features replaced, such as ligatures; it does not print or export.",
    ),
    (
        "showCharacterAlternates",
        "With the Type tool, selecting one character shows a row of its alternate glyphs beside it on the canvas to choose from.",
    ),
    (
        "highlightSubstitutedFonts",
        "A pink highlight on the canvas marks text drawn in a substitute font because its font is missing; it does not print or export.",
    ),
    (
        "invertTextSelection",
        "Text selected with a Type tool shows with the colors under it inverted and a line around it, instead of a blue tint. Windows that cannot invert colors, such as those drawn with OpenGL, keep the tint, and so do selections with too many parts to invert in one frame.",
    ),
    ("placeholderText", "New type made with a Type tool starts with placeholder text, selected, so typing replaces it."),
    ("typedLists", "Typing a list marker such as 1. or * and then a space at the start of a paragraph makes the paragraph a list."),
    ("fontsFolder", "Fonts in this folder show in the font menus and can be used without being installed."),
    (
        "loadDocumentFonts",
        "A document that opens without some of its fonts uses the matching ones in the Fonts folder next to it while it is open; nothing is copied or installed.",
    ),
    (
        "overrideCharColor",
        "Applying a graphic style to type removes the characters' own fill or stroke where the style has one, so the style's paint shows.",
    ),
    ("alignGlyphBoundsPoint", "Align and Distribute measure point type by the ink of its glyphs instead of its em box."),
    ("alignGlyphBoundsArea", "Align and Distribute measure area type by the ink of its glyphs instead of its frame."),
    ("typeGlyphBounds", "The bounding box and the Transform panel measure point type by the ink of its glyphs instead of its em box."),
    // Selection & Anchor Display
    ("selectionTolerance", "How near, in pixels, the pointer must be to an object, anchor or handle for a click to select it."),
    (
        "marqueeSelection",
        "Whether the Selection tool's box selects objects it touches or only those fully inside; Drag Direction selects those inside on a drag to the right. E reverses it mid-drag.",
    ),
    ("selectBlendsAndEnvelopesByArt", "Select blends and envelopes by clicking the artwork they draw."),
    ("objectSelectionByPathOnly", "A click selects a filled object only on its path, not inside its fill."),
    (
        "selectInsideUnfilledShapes",
        "A click inside a closed shape with no fill selects the shape when nothing else is there, unless Object Selection by Path Only is on or the view is Outline; off, a click that hits nothing else starts a selection box.",
    ),
    (
        "highlightSimilarObjects",
        "Before Global Edit starts, with the Selection tool active and one object selected, the other objects Start Global Edit would take are outlined, except while a drag edits the document; off, they are outlined only while Global Edit is on.",
    ),
    (
        "snapToPointTolerance",
        "How near, in pixels, a point must come to an anchor or ruler guide for Snap to Point to snap it; with Smart Guides on, Smart Guides' Snapping Tolerance applies instead.",
    ),
    (
        "ctrlClickSelectsBehind",
        "With the Selection tool, Cmd/Ctrl-click selects the object under the selected one at the pointer; each further click goes one object deeper.",
    ),
    (
        "keepDrawingToolDuringSelectionHold",
        "While you hold Cmd/Ctrl with a drawing tool, Switch Selection Tools changes the temporary selection tool. Release Cmd/Ctrl to reset the choice.",
    ),
    ("zoomToSelection", "Zoom In and Zoom Out bring the center of the selection to the middle of the view."),
    (
        "arrowKeysNudgeAfterLayersClick",
        "After any click on a row of the Layers panel, the arrow keys nudge the selected art. Off, they do so after a click that selects art, and after other clicks they move the highlight through the rows. After a click that selects art, a click on the selection square or target circle of a row with no art to select leaves the arrow keys as they are.",
    ),
    (
        "moveLockedWithArtboard",
        "Locked and hidden artwork inside an artboard moves, scales and is copied with the artboard, as the other artwork does.",
    ),
    (
        "reshapeKeepsHandleAngles",
        "When you drag a curved segment, both of its handles keep their directions and only change length; a handle pushed through its anchor makes that anchor a corner. Shift-drag overrides this and bends perpendicular to the chord, which can change both handle directions.",
    ),
    (
        "reshapeBendsNearPointer",
        "When you drag a curved segment, the handle nearer the pointer moves more, so the curve bends mostly where you grab it. Off, both handles move alike. Keep Handle Angles When Reshaping Segments and Shift-drag override this.",
    ),
    (
        "cmdDragScalesHandles",
        "With the Direct Selection tool, a Cmd/Ctrl-drag of a direction handle lengthens or shortens both handles of its anchor by the same percentage and keeps their directions. When off, it mirrors the opposite handle at the same length.",
    ),
    (
        "arrowKeysMoveHandles",
        "The arrow keys move direction handles picked with the Direct Selection or Shared Points tool by the Keyboard Increment. Shift moves ten times as far and Cmd/Ctrl moves a tenth as far. With this preference off, with no handle picked, or with Alt/Option held, the arrow keys work on the selection.",
    ),
    (
        "altDragKeepsCopy",
        "Once an Alt/Option-drag on the canvas shows a copy, letting go of Alt/Option before the mouse button keeps the copy; Escape still cancels the drag. When off, the drag copies only if Alt/Option is down when you release the mouse button. On or off, an Alt/Option-drag that starts on one of several selected width points stays a copy.",
    ),
    (
        "reflectDragDrawsAxis",
        "With the Reflect tool, a drag draws the mirror line from the point where you press to the pointer, and an outline shows where moved art was. Hold Alt/Option as you release to keep the original and add a copy. When off, a drag turns the mirror line about the reference point.",
    ),
    ("anchorSize", "The size of anchor points and direction handle ends on the canvas; larger anchors can also be picked from farther away."),
    ("handleStyle", "Draws the ends of direction handles as solid dots, hollow dots or larger solid dots."),
    ("highlightAnchorsOnHover", "With the Direct Selection tool, the anchor under the pointer is highlighted."),
    (
        "highlightNearestScissorsCut",
        "With the Scissors tool, the nearest point a click could cut is highlighted while you hover, even while the pointer is not on that point.",
    ),
    (
        "showHandlesMultipleAnchors",
        "Shows direction handles when more than one anchor is selected; off, only the handles of selected segments show, and those of an anchor selected on its own with the ones that face it.",
    ),
    (
        "hideAnchorsWithSelectionAndShapeTools",
        "With the Selection, Rectangle, Rounded Rectangle, Ellipse, Polygon and Star tools, objects selected whole show their outline and bounding box without anchor points; anchors picked with the Direct Selection tool and single points still show.",
    ),
    (
        "markPathStart",
        "Draws a red ring around the first anchor of each selected path, with any tool. While a tool draws on from an end of an open path, the ring marks its other end even if the path is unselected.",
    ),
    ("hideCornerWidgetAbove", "Corner widgets hide on corners whose angle is greater than this many degrees."),
    ("penRubberBand", "The Pen tool previews the next segment from the last anchor to the pointer before you click."),
    ("curvatureRubberBand", "The Curvature tool previews the curve to the pointer before you place the next point."),
    // Units
    (
        "unitsGeneral",
        "The unit for new documents from built-in sizes other than pixel sizes and for opened files that record no unit; choosing one here and clicking OK also sets the active document's units.",
    ),
    ("unitsStroke", "Stroke weights, dashes and gaps show in this unit, and numbers typed for them are read in it."),
    (
        "unitsType",
        "Font Size and Baseline Shift in the Character controls use this unit when the workspace follows Preferences. Bare numbers use the displayed unit unless Numbers Without Units Are Points is on for picas.",
    ),
    (
        "unitsAsianType",
        "Leading in the Character controls shows in this unit. Bare numbers use it unless Numbers Without Units Are Points is on for picas.",
    ),
    ("dimensionOptionsPerDocument", "Save measurement units, precision, and scale with the active document."),
    ("numbersWithoutUnitsArePoints", "When on, a number typed without a unit into a field in picas is read in points."),
    (
        "transformUnitSteps",
        "X, Y, W and H step by 0.1 in Inches, Centimeters, Feet, Feet & Inches, Yards and Meters with the arrow keys, the wheel or a drag on the label. When off, they step by 1, as in the other units. The position of ruler guides and the lengths in Artboard Options step as if this were always on.",
    ),
    (
        "sizeUnitMenu",
        "Lists the units in the context menu of W and H, in place of the text editing commands. Both fields show in the unit you pick. The choice ends when you select something else, pick the General unit, change the General unit, or turn this off. The document's units do not change.",
    ),
    ("identifyObjectsBy", "With XML ID, object names show as XML IDs in the Layers panel, the Variables panel and Layer Options."),
    // Guides & Grid
    (
        "__snapToGrid",
        "Snaps drawing, moving and scaling to the grid's subdivisions, even while the grid is hidden; while it is on, Snap to Pixel does not apply.",
    ),
    ("guideColor", "The color of guides that are not selected; an artboard with a Guide Label draws its own guides in the label's color instead."),
    ("guideStyle", "Draws guides as solid lines or as dots, including the guides already in the document."),
    (
        "lockGuidesByDefault",
        "With this on, guides are locked when VectorCraft starts; changing this option locks or unlocks them at once, and View › Guides › Lock Guides still changes the lock.",
    ),
    (
        "cmdRulerDragArtboardGuides",
        "With this on, holding Cmd/Ctrl as you start dragging from a ruler makes a guide on the active artboard only, or a canvas guide with the Artboard tool.",
    ),
    ("gridColor", "The color of the grid; the lines between major gridlines are drawn in a fainter shade of it."),
    ("gridStyle", "Draws the grid as lines, or as dots along the major gridlines at each subdivision."),
    (
        "snapKeyboardNudgesToGrid",
        "Moves selected artwork or anchors to the next gridline with a plain arrow key when Snap to Grid is on. Pixel-aligned artwork passes a gridline too near for it to reach.",
    ),
    (
        "gridlineEvery",
        "The distance between major gridlines, in every open document and in new ones; a VectorCraft document opens with the grid it was saved with.",
    ),
    (
        "gridSubdivisions",
        "How many parts each major grid square is divided into; Snap to Grid snaps to these parts, even when the zoom hides their lines.",
    ),
    ("gridsInBack", "Draws the grid behind the artwork; off, the grid is drawn over it."),
    ("showPixelGrid", "In Pixel Preview at 600% zoom or more, the active view shows a line at the edge of every document pixel over the artwork."),
    ("patternTileEdgeColor", "The color of the tile edge and the dashed swatch bounds shown while you edit a pattern."),
    ("transparencyGridByDefault", "Show the transparency grid in documents without their own View menu setting."),
    ("transparencyGridOverride", "Use these colors and size in every document that shows the transparency grid."),
    ("transparencyGridSize", "The size of each transparency grid square on screen."),
    ("transparencyGridColor1", "The first transparency grid color. Set both colors the same for a solid background."),
    ("transparencyGridColor2", "The second transparency grid color. Set both colors the same for a solid background."),
    // Smart Guides
    (
        "__smartGuides",
        "Snaps drawing, moving and transforming to nearby art and shows guides and labels; Pixel Preview turns them off, and Snap to Grid snaps to the grid instead.",
    ),
    ("smartGuideColor", "The color of Smart Guide lines and labels."),
    (
        "alignmentGuides",
        "Shows lines where art lines up with an edge or center, and dotted guides where art meets a gridline. With this off, Snap to Glyph does not apply.",
    ),
    ("objectHighlighting", "With a selection tool, outlines the unselected object under the pointer in its layer color while you are not dragging."),
    ("transformToolsGuides", "Shows the size or angle next to the pointer while you scale, rotate, shear or reflect art."),
    ("constructionGuides", "While you draw, points snap to lines at the chosen Angles through the point the segment or shape starts from."),
    ("constructionAngles", "The set of angles the construction guides follow while Construction Guides is on."),
    (
        "typePathAngleTicks",
        "While you drag a bracket of type on a circle or an ellipse, shows a tick every 5 degrees around it and snaps the bracket to a nearby tick.",
    ),
    (
        "rotationAngleTicks",
        "While you rotate art or guides by dragging, shows angle ticks around the pivot and snaps the turn to a tick the pointer comes near.",
    ),
    ("rotationTickStep", "This angle spaces ticks in both directions from the drag start. The gap opposite the start can be uneven."),
    ("rotationShiftStep", "Shift uses this step from the drag start. The Parametric Shape rotation handle counts from upright."),
    (
        "rotationCtrlAxisLock",
        "While you drag with the Rotate tool, hold Ctrl to lock the line from the reference point to the pointer to the nearest horizontal or vertical direction. With this off, Ctrl does not change the rotation.",
    ),
    (
        "rotationLevelGuides",
        "While you rotate art by dragging, snaps the turn to one that lines two anchors up horizontally or vertically, and shows a line through them.",
    ),
    ("anchorPathLabels", "Names what a point snaps to, such as an anchor, a path or an alignment; off, points snap the same way without the names."),
    ("measurementLabels", "Shows distances, angles and how far art has moved next to the pointer while you draw or move it."),
    ("spacingGuides", "Snaps moved or resized art to the same gap as between nearby objects, and marks the equal gaps."),
    (
        "drawingSpacingGuides",
        "Matches nearby gaps when dragging page-aligned rectangles and ellipses from a corner. Requires Smart Guides and Spacing Guides. \
         Pauses with Shift, Alt, Space or perspective.",
    ),
    (
        "distanceGuides",
        "With something selected, holding Alt/Option over another object or an artboard shows the distances between it and the selection.",
    ),
    (
        "snapToLastLocation",
        "A selection dragged back to within the Snapping Tolerance of where the drag began goes back to exactly that place; a copy does not.",
    ),
    (
        "snapMovedNearest",
        "With Smart Guides on, art dragged from inside it also lands its nearest anchor or edge on the anchors and paths of other art, unless its bounds line up sooner.",
    ),
    ("preferSnapTargetsOverGrid", "Prefer nearby Snap to Point and Smart Guide targets. Use the grid when no target is within reach."),
    ("allowSnapping", "Turn this off to suspend Smart Guides and every snapping mode without changing which ones are on."),
    ("snapToSlices", "With Smart Guides on, snaps to the edges and centers of the slices drawn with the Slice tool while they are shown."),
    ("forceSnapToGrid", "When Snap to Grid is on, always use the nearest grid line. Turn this off to snap only within two pixels on screen."),
    (
        "snappingTolerance",
        "How near on screen the pointer or a dragged point must come to art for Smart Guides to snap to it; the distance is the same at every zoom.",
    ),
    ("snapTangent", "Snaps the end of a line segment, or a circle drawn from its center, so that it touches a nearby curve."),
    (
        "snapMovedTangent",
        "With Smart Guides and Snap to Tangent on, dragged art lands where its outline is tangent to a nearby path, or to two paths at once, unless its bounds line up sooner.",
    ),
    ("snapPerpendicular", "Snaps the end of a line segment so that it meets a nearby straight segment at a right angle."),
    (
        "snapActiveArtboardOnly",
        "Points and moved art snap only to art whose bounds touch the active artboard, and to no other artboard; ruler guides and the grid still snap.",
    ),
    (
        "snapIsolatedGroupOnly",
        "In isolation mode, points and moved art snap only to art inside the isolated group; ruler guides and the grid still snap.",
    ),
    // Slices
    ("showSliceNumbers", "Shows each slice's number in a box at its top left on the canvas; off, the slice outlines still show."),
    ("sliceLineColor", "The color of user and object slice outlines and their number boxes; auto slices use a dimmer shade of it."),
    // Hyphenation
    (
        "hyphenationLanguage",
        "New type takes this language while Document Setup's language is English: USA and [Normal Character Style] sets none; type already in a document keeps its own language.",
    ),
    (
        "hyphenationExceptions",
        "In paragraphs with Hyphenate on, a listed word breaks only at the hyphens typed in it, or nowhere when it has none, whatever its case; Korean words take no hyphen, and Indian-language words do not break inside a character cluster.",
    ),
    // Plug-ins & Scratch Disks
    (
        "pluginsFolder",
        "On the desktop, this folder's .wasm plug-ins load at startup and when OK sets a new folder, except in Safe Mode; one that asks for permissions loads only after you grant them. The web version loads none.",
    ),
    (
        "pluginInstructionBudget",
        "The larger budget raises each object filter run's base instructions fivefold and keeps the same allowance per input byte; heavy filters, live effects, exporters and importers keep their own limits.",
    ),
    (
        "pluginZipArchives",
        "On the desktop, Install Plug-in… also offers .zip files and installs a .wasm or .vcplugin plug-in from inside one, asking which when it holds several. The plug-in still asks for approval like a plug-in file.",
    ),
    ("scratchPrimary", "The first scratch disk choice: Startup, None or a folder path; VectorCraft stores it but does not use scratch disks yet."),
    ("scratchSecondary", "The second scratch disk choice: Startup, None or a folder path; VectorCraft stores it but does not use scratch disks yet."),
    // User Interface
    ("uiBrightness", "How light or dark the interface is."),
    ("uiColorScheme", "The set of colors the interface is drawn in."),
    (
        "uiContrast",
        "High uses higher contrast for interface text, keyboard focus indicators, and outlines of selected controls. System uses High while the system's own settings ask for more contrast.",
    ),
    ("uiAccent", "The color of controls that are on, chosen or focused; the menu is dimmed while the Color Scheme has an accent of its own."),
    (
        "canvasColor",
        "The color of the canvas around the artboards; Match User Interface Brightness takes it from Brightness. Outline view always shows it white.",
    ),
    ("showArtboardShadows", "Shows the shadows around artboards in normal Preview."),
    (
        "panelDividers",
        "The lines between the sections of panels and between the groups of the toolbars, the Control bar, the Document Bar and the status bar. In these bars Accent Glow is a plain line. Accent Tint and Accent Glow use the accent color of the interface. With high contrast the lines keep their high contrast color, and this setting has no effect.",
    ),
    (
        "underlinePanelLabels",
        "Underlines the labels in the Control bar and the panels that open a panel or more settings, such as Stroke, Opacity and Style; off, a label is underlined only while the pointer is over it or it has the keyboard focus. With high contrast the labels stay underlined.",
    ),
    (
        "autoCollapseIconPanels",
        "A panel opened from its icon closes when you press Esc or click outside it; off, it stays open until you click an icon.",
    ),
    (
        "taskBarPaintPopover",
        "Open the Fill and Stroke color palette at the Contextual Task Bar. Off, the chips open the Swatches panel in its usual place.",
    ),
    (
        "hideStatusBarSnapping",
        "The status bar leaves out its Smart Guides, Snap to Point and Snap to Grid buttons and its Smart Guides and Snapping menus; the View menu and the shortcuts still change snapping.",
    ),
    (
        "showStatusBarTimings",
        "The status bar shows how long the last canvas render and the last interface frame took, and the frame rate, when it has room for them. You can also turn this on or off in the menu you get by right-clicking an empty part of the status bar.",
    ),
    (
        "hidePropertiesSnapOptions",
        "The Properties panel leaves out the Snap Options section it shows with nothing selected; the View menu and the shortcuts still change snapping.",
    ),
    ("toolGroupLabels", "Shows each tool group's name above its tools in the toolbar; off, the groups follow one another with nothing between them."),
    (
        "toolStripsInRow",
        "A tool group you tear off a toolbar opens as a row of tools; off, it opens as a column. Groups already torn off keep their layout.",
    ),
    (
        "addToolSubmenus",
        "The Add Tool… menu of a toolbar you made lists the tools in an Add Tool submenu, with a submenu for each heading, beside Add Command and Add Menu Item; off, the menu lists the tools itself.",
    ),
    ("uiToolIcons", "The pictures the tools are shown with: Classic, based on the tool icons of version 0.24, or Current."),
    (
        "toolIconSize",
        "The size of the tool buttons and their icons in the Tools panel, its flyouts and the toolbars you made. The rest of the window keeps its size; UI Scaling changes everything.",
    ),
    ("menuToggleCheckmarks", "Menu toggles such as Show Rulers keep a fixed label and show a checkmark when enabled."),
    ("windowPanelsInOneList", "Show grouped panels, bars, and library menus directly in the Window menu, including Fonts and Retype from Type."),
    (
        "openDocumentsAsTabs",
        "From now on, documents you open or create open as tabs; off, each opens in a floating window. Documents already open stay where they are.",
    ),
    ("largeTabs", "Makes the document tabs taller. Their names keep their size."),
    ("compactTabs", "Makes document tabs and panel tabs shorter to save vertical space. Large Tabs keep their height."),
    ("regularWidthTabTitles", "Shows document tab names in the regular semibold interface face instead of the narrower condensed face."),
    (
        "titleBar",
        "What draws the window's title bar from the next start: System uses the desktop's, VectorCraft uses its own on every desktop, and Automatic uses its own only where the desktop draws none.",
    ),
    (
        "systemTitleBar",
        "From the next start, the system draws the window's title bar where VectorCraft would otherwise draw its own; on Linux and the BSDs, the VECTORCRAFT_TITLEBAR variable takes precedence.",
    ),
    (
        "appTitleBar",
        "From the next start, VectorCraft draws the window's title bar even where the desktop would draw it, unless System Title Bar is on or the VECTORCRAFT_TITLEBAR variable chooses it.",
    ),
    ("uiScaling", "Makes the interface larger or smaller; art on the canvas keeps its size at the same zoom."),
    ("scaleCursorWithUi", "The tool pointers VectorCraft draws grow and shrink with UI Scaling; off, they keep their size."),
    ("interfaceLanguage", "The language of the interface; Auto uses the system's language. The dialog switches language as soon as you choose one."),
    (
        "uiDirection",
        "Which way the interface is laid out: Language follows the interface language, right to left for Arabic, Hebrew and Persian; Left to Right and Right to Left keep one direction for every language.",
    ),
    // Performance
    ("gpuPerformance", "Animated Zoom works only while this is on; off, Animated Zoom is dimmed and zooming does not animate."),
    (
        "animatedZoom",
        "The wheel's zoom glides in, and the Zoom tool zooms as you drag sideways or hold it down; off, the Zoom tool zooms to the area you drag across.",
    ),
    (
        "gpuPreference",
        "From the next start, the desktop version shows the canvas through this kind of graphics processor; the artwork is drawn on the CPU either way. Automatic prefers the integrated one on Windows and macOS. The web version does not use it.",
    ),
    (
        "lowLatencyDrawing",
        "From the next start, the window shows frames without waiting for the display to refresh, at most 240 a second; off, the display paces them. A present mode set at launch overrides it.",
    ),
    (
        "historyStates",
        "The most undo steps each document keeps; lowering it drops the oldest steps when you click OK. Steps can also go sooner when they use too much memory.",
    ),
    (
        "realTimeDrawing",
        "Shows the artwork changing while you drag; off, outlines follow the drag and the artwork changes when you release. A ruler guide always moves as you drag.",
    ),
    (
        "renderThreads",
        "How many worker threads draw the artwork; with Automatic Render Threads on, the count VECTORCRAFT_RENDER_THREADS gives when it is set, otherwise one for each processor thread VectorCraft may use, at most 64 (none when it may use only one), and with 0, none. The web version always uses none.",
    ),
    (
        "linuxDisplayServer",
        "From the next start on a Wayland desktop, X11 (XWayland) opens the window through XWayland; the other choices do so only when a pen is attached.",
    ),
    (
        "monitorProfileDisplay",
        "Converts the artwork and artboards on the canvas to the display's color profile where the system does not already do so; off, the canvas is drawn in sRGB.",
    ),
    // File Handling
    ("backgroundSave", "On the desktop, a save to a file is written in the background while you keep editing; off, you wait until it is written."),
    (
        "backgroundExport",
        "On the desktop, exports to files and packages are written in the background while you keep editing; off, you wait for them.",
    ),
    ("exportAsRasterOptions", "Shows raster format settings in Export As before you choose a destination."),
    (
        "warnTypeOverArtboardEdge",
        "An export that crops to its artboards or pages warns about type whose letters run over an edge, naming the objects, as the part past the edge isn't drawn; off, type isn't checked against the edges.",
    ),
    (
        "autosaveRecovery",
        "Every few minutes, keeps a recovery copy of each document with unsaved changes made since its last copy; off, no timed copies are made.",
    ),
    ("autosaveInterval", "How many minutes pass between recovery copies while Automatically Save Recovery Data is on."),
    (
        "recoveryFolder",
        "On the desktop, the folder recovery copies are kept in; leave it blank for VectorCraft's own folder. The web version keeps them in the browser.",
    ),
    (
        "saveToFileAutomatically",
        "On the desktop, every few minutes saves the document in front to its own .vectorcraft file when it has unsaved changes; documents never saved, in another format, converted from an older version (marked [Converted]) or recovered still need File › Save. A document whose changed-on-disk question was canceled waits until its file changes again.",
    ),
    ("saveToFileInterval", "How many minutes pass between automatic saves while Save Changes to File Automatically is on."),
    ("recoveryOffForComplex", "No timed recovery copies are made of documents with more than 20,000 objects."),
    (
        "recentFilesCount",
        "Open Recent Files and the Home screen list at most this many recent files; 0 lists none, and VectorCraft still remembers up to 30.",
    ),
    (
        "lowResProxyEps",
        "When a document opens, a linked EPS image that shows its saved preview keeps it instead of reading the EPS file again; changed files still follow Update Links.",
    ),
    ("pdfImportEmbeddedFonts", "Uses a PDF's embedded glyphs for imported text when its font is missing; off, it uses the fallback font."),
    (
        "svgImportStandardSizing",
        "Uses 96 SVG pixels per inch. Pixel-sized and unitless artwork opens at 75% of its legacy size when neither root dimension is physical.",
    ),
    (
        "smoothBitmaps",
        "Smooths images unless Pixel Preview draws its own pixel raster and uses the setting below. \
         When off, image pixels have hard edges.",
    ),
    (
        "antiAliasedBitmaps",
        "Smooths images while Pixel Preview draws its own pixel raster; otherwise the setting above applies. \
         When off, image pixels have hard edges.",
    ),
    (
        "updateLinks",
        "When a linked file changes, Automatically reads it again, Ask When Modified asks you first, and Manually leaves it and shows a note in the status bar.",
    ),
    (
        "pdfTextAs",
        "The text of a PDF you open or embed comes in as editable type, or as outlines that look the same on a computer without its fonts.",
    ),
    ("pdfTextAsForAi", "Use Import PDF Text As when importing the PDF pages of an AI file. Restored editing artwork keeps its editable type."),
    (
        "templatesFolder",
        "On the desktop, the folder New from Template… and Save as Template… start in; leave it blank for VectorCraft Templates in your documents folder.",
    ),
    (
        "editOriginalSystemDefaults",
        "Edit Original opens a linked file in the system's default app for its type; off, a linked raster image opens in PhotoCraft where it is installed.",
    ),
    (
        "appendConverted",
        "A file saved by an older VectorCraft version opens with [Converted] after its name, and Save asks where to save it; off, Save replaces the file.",
    ),
    (
        "useCompression",
        "VectorCraft files and templates are saved compressed, so they are smaller, unless a save says otherwise; saves for versions that cannot open compressed files stay uncompressed.",
    ),
    (
        "explorerAppIcon",
        "File Explorer and file dialogs show VectorCraft files and templates with the icon of the app that opens them, so they don't look like exported images; off, they show a picture of the artwork.",
    ),
    (
        "hostSaveInPlace",
        "Save sends a document the hosting page opened back to the page under the file's name and in its format; a file VectorCraft can't save back still asks. Off, the first Save asks for a name and a format.",
    ),
    // Clipboard Handling
    (
        "copyAsSvg",
        "Copy and Cut also give other apps SVG code of the art; on the desktop, the code is not copied as text when the art embeds more than 1 MiB of images.",
    ),
    ("copyAsPdf", "On the desktop, Copy and Cut also give other apps a PDF of the art."),
    ("copyAicb", "VectorCraft stores this choice. Windows Copy and Cut offer simple paths independently of it."),
    (
        "aicbMode",
        "Preserve Paths or Preserve Appearance and Overprints for the legacy vector clipboard; VectorCraft stores the choice but does not use it yet.",
    ),
    (
        "pasteTextFormatting",
        "Keep Formatting keeps the styles of text copied from VectorCraft type when it is pasted into type; Keep Plain Text gives it the style where it lands.",
    ),
    // Appearance of Black
    (
        "blackOnScreen",
        "Display All Blacks as Rich Black shows pure CMYK black (black ink alone at 100%) as RGB black on the canvas; Display All Blacks Accurately converts it through the CMYK working space.",
    ),
    (
        "blackOutput",
        "Output All Blacks as Rich Black draws pure CMYK black as RGB black in RGB and grayscale raster exports, Print as Bitmap, and the art (not images or art printed as pixels) of CMYK documents that a Windows printer driver prints in sRGB without a printer profile; it does not change vector exports, CMYK JPEG, TIFF and PSD, or other printing.",
    ),
    // Devices
    (
        "touchWorkspace",
        "On a touch screen, switches to the Touch workspace; turning this off, or losing the touch screen, goes back to the workspace it switched from.",
    ),
    (
        "touchGestures",
        "A two-finger tap on the canvas undoes, or switches between selection and drawing tools in the Touch workspace, and a three-finger tap redoes; neither works in Presentation Mode.",
    ),
];

/// The sentence that describes the setting `key`, in English, or `None` when it has none yet.
pub fn description(key: &str) -> Option<&'static str> {
    DESCRIPTIONS.iter().find(|(k, _)| *k == key).map(|(_, s)| *s)
}
