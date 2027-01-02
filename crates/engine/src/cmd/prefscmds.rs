//! Preferences (Edit → Preferences): `prefs.get`, `prefs.set`, `prefs.reset`, `prefs.list`,
//! `prefs.export`, `prefs.import`.
//!
//! [`PREF_SPECS`] is the single source of truth for every preference: its category, section,
//! label, value kind and where people change it ([`PrefControl`]). The Preferences dialog renders from it and
//! `prefs.set` validates with it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{CommandSpec, EngineError, Result, Session, always, bad, cmd, switch_or, text_param};
use crate::file_access::{self, AutomationRoots};
use crate::units::Measure;
use crate::{CONVERT_TO_ARTBOARDS_OFFSET_RANGE, ConfinedFolder, Prefs};
use vectorcraft_doc::process_setting::SavedSetting;
use vectorcraft_doc::{GridPrefs, Unit};
use vectorcraft_tools::addons::measure_inspect::DIVISIONS_RANGE;
use vectorcraft_tools::rotation_step;

/// The roots that some folder preferences keep to while the rest are saved with the caller's access.
struct FolderRoots {
    roots: Arc<AutomationRoots>,
    keys: Vec<&'static str>,
}

thread_local! {
    /// What [`with_folder_roots`] put in force on this thread.
    static FOLDER_ROOTS: RefCell<Option<FolderRoots>> = const { RefCell::new(None) };
}

/// Runs `run`, a `prefs.set`, with the folder preferences `keys` kept inside `roots` as well as inside the roots in
/// force. The other preferences keep the caller's access.
pub fn with_folder_roots<T>(roots: Arc<AutomationRoots>, keys: Vec<&'static str>, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<FolderRoots>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FOLDER_ROOTS.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(FOLDER_ROOTS.with(|slot| slot.replace(Some(FolderRoots { roots, keys }))));
    run()
}

/// The roots that [`with_folder_roots`] keeps the folder preference `key` to, narrowed to those in force.
fn extra_folder_roots(key: &str) -> Option<Arc<AutomationRoots>> {
    let extra = FOLDER_ROOTS.with(|slot| {
        let held = slot.borrow();
        held.as_ref().filter(|held| held.keys.contains(&key)).map(|held| held.roots.clone())
    })?;
    Some(file_access::current().map_or_else(|| extra.clone(), |current| current.intersect(&extra)))
}

/// What kind of value a preference holds.
#[derive(Clone, Copy, Debug)]
pub enum PrefKind {
    Bool,
    /// A number in `min..=max` shown with `unit` ("pt", "px", "°", "%", "min", "").
    Num {
        min: f64,
        max: f64,
        unit: &'static str,
    },
    /// A length in points in `min..=max`, shown and typed in the unit of `measure` (also given
    /// as a string with a unit, "5 mm").
    Length {
        min: f64,
        max: f64,
        measure: Measure,
    },
    /// A whole number in `min..=max`.
    Int {
        min: i64,
        max: i64,
    },
    /// One of (value, label).
    Choice(&'static [(&'static str, &'static str)]),
    /// `#rrggbb`.
    Color,
    Text,
}

#[derive(Clone, Copy, Debug)]
pub struct PrefSpec {
    pub key: &'static str,
    pub category: &'static str,
    /// Group heading inside the category ("" = none).
    pub section: &'static str,
    pub label: &'static str,
    pub kind: PrefKind,
    /// Where people change it.
    pub control: PrefControl,
}

/// Where people change a preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefControl {
    /// A row in the Preferences window. The window leaves the row out where the preference has no effect.
    Row,
    /// Another control, named here in English. The app still reads the preference.
    At(&'static str),
    /// A gesture that always works, named here in English. The preference is stored and nothing reads it.
    Always(&'static str),
}

impl PrefControl {
    /// The English name of the control or gesture that replaces the Preferences window's row, `None` for a row.
    pub fn place(self) -> Option<&'static str> {
        match self {
            PrefControl::Row => None,
            PrefControl::At(place) | PrefControl::Always(place) => Some(place),
        }
    }
}

/// Categories in Illustrator's order.
pub const PREF_CATEGORIES: &[&str] = &[
    "General",
    "Selection & Anchor Display",
    "Type",
    "Units",
    "Guides & Grid",
    "Smart Guides",
    "Slices",
    "Hyphenation",
    "Plug-ins & Scratch Disks",
    "User Interface",
    "Performance",
    "File Handling",
    "Clipboard Handling",
    "Appearance of Black",
    "Devices",
];

/// Every unit as (`Unit::key`, `Unit::label`).
pub const UNITS: &[(&str, &str)] = &[
    ("points", "Points"),
    ("picas", "Picas"),
    ("inches", "Inches"),
    ("millimeters", "Millimeters"),
    ("centimeters", "Centimeters"),
    ("pixels", "Pixels"),
    ("feetInches", "Feet & Inches"),
    ("meters", "Meters"),
    ("yards", "Yards"),
    ("feet", "Feet"),
];
/// The Type preference and workspace choices, including the unit for Japanese font sizes.
pub const TYPE_UNITS: &[(&str, &str)] = &{
    let mut out = [(Unit::Q.key(), Unit::Q.label()); UNITS.len() + 1];
    let mut i = 0;
    while i < UNITS.len() {
        out[i] = UNITS[i];
        i += 1;
    }
    out
};
/// What Units › East Asian Type offers, as (`Unit::key`, `Unit::label`): [`Unit::EAST_ASIAN`].
pub const EAST_ASIAN_UNITS: &[(&str, &str)] = &{
    let mut out = [("", ""); Unit::EAST_ASIAN.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = (Unit::EAST_ASIAN[i].key(), Unit::EAST_ASIAN[i].label());
        i += 1;
    }
    out
};
const LINE_STYLE: &[(&str, &str)] = &[("lines", "Lines"), ("dots", "Dots")];
/// The sets of Smart Guides › Construction Guide Angles (`constructionAngles`), as (value, label). The first one is the
/// default.
pub const CONSTRUCTION_ANGLES: &[(&str, &str)] = &[
    ("90° & 45° Angles", "90° & 45° Angles"),
    ("30° Angles", "30° Angles"),
    ("45° Angles", "45° Angles"),
    ("60° Angles", "60° Angles"),
    ("90° Angles", "90° Angles"),
    ("90° & 45° & 30° Angles", "90° & 45° & 30° Angles"),
];
/// Performance › Graphics Processor (`gpuPreference`), read by the desktop app at startup. The
/// values are WebGPU's power preferences plus `automatic`; 0.5.0's default, `powerSaving`, reads as
/// `automatic` (#502).
pub const GPU_PREFERENCES: &[(&str, &str)] =
    &[("automatic", "Automatic"), ("lowPower", "Power Saving (integrated)"), ("highPerformance", "High Performance (discrete)")];
/// Performance › Linux Display Server (`linuxDisplayServer`), read by the desktop app at startup:
/// `x11` opens the window through XWayland on a Wayland session, where dropped files arrive
/// (winit 0.30 has no Wayland drag and drop, #1151); `automatic` and `x11WithPen` do the same only
/// when a pen is attached as the app starts: under XWayland a drawing tablet's pen draws as a mouse
/// (#2028, #4967).
const LINUX_DISPLAY_SERVERS: &[(&str, &str)] =
    &[("automatic", "Automatic"), ("x11", "X11 (XWayland)"), ("x11WithPen", "X11 (XWayland) When a Pen Is Attached")];
const BLACK: &[(&str, &str)] = &[("accurate", "Display All Blacks Accurately"), ("rich", "Display All Blacks as Rich Black")];
const BLACK_OUT: &[(&str, &str)] = &[("accurate", "Output All Blacks Accurately"), ("rich", "Output All Blacks as Rich Black")];

/// One [`PREF_SPECS`] entry: `p!(key, category, section, label, kind)`, with a row in the Preferences window.
/// `p!(at "place", …)` is changed by the control named and has no row; `p!(always "gesture", …)` is stored
/// but no longer read, because the gesture named always works ([`PrefControl`]).
macro_rules! p {
    (at $place:literal, $($rest:tt)*) => {
        PrefSpec { control: PrefControl::At($place), ..p!($($rest)*) }
    };
    (always $gesture:literal, $($rest:tt)*) => {
        PrefSpec { control: PrefControl::Always($gesture), ..p!($($rest)*) }
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, bool) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Bool)
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, num($min:expr, $max:expr, $unit:literal)) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Num { min: $min, max: $max, unit: $unit })
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, len($min:expr, $max:expr, $m:ident)) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Length { min: $min, max: $max, measure: Measure::$m })
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, int($min:expr, $max:expr)) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Int { min: $min, max: $max })
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, choice($c:expr)) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Choice($c))
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, color) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Color)
    };
    ($key:literal, $cat:literal, $sec:literal, $label:literal, text) => {
        p!(@row $key, $cat, $sec, $label, PrefKind::Text)
    };
    (@row $key:expr, $cat:expr, $sec:expr, $label:expr, $kind:expr) => {
        PrefSpec { key: $key, category: $cat, section: $sec, label: $label, kind: $kind, control: PrefControl::Row }
    };
}

/// A preference of each kind that has no row in the Preferences window, for the tests of [`PrefControl`].
#[cfg(test)]
pub(crate) const ROWLESS_SAMPLES: [PrefSpec; 2] = [
    p!(at "Layers panel menu", "showToolTips", "General", "Options", "Show Tool Tips", bool),
    p!(always "Shift+Click with the Pen tool", "cornerRadius", "General", "", "Corner Radius", len(0.0, 1296.0, General)),
];

pub const PREF_SPECS: &[PrefSpec] = &[
    // General
    p!("keyboardIncrement", "General", "", "Keyboard Increment", len(0.001, 1296.0, General)),
    p!("constrainAngle", "General", "", "Constrain Angle", num(-360.0, 360.0, "°")),
    p!("cornerRadius", "General", "", "Corner Radius", len(0.0, 1296.0, General)),
    p!("pasteOffset", "General", "", "Paste Offset", len(0.0, 1296.0, General)),
    p!("disableAutoAddDelete", "General", "Options", "Disable Auto Add/Delete", bool),
    p!("interpolateControlPoints", "General", "Options", "Interpolate Control Points When Moving Anchors", bool),
    p!("deleteKeepsPathsJoined", "General", "Options", "Delete Removes Anchor Points and Keeps Paths Joined", bool),
    p!("doubleClickAddsAnchorPoints", "General", "Options", "Double-Click Adds Anchor Points", bool),
    p!(at "Arc Segment Tool Options", "easeArcEnds", "General", "Options", "Ease Arc Ends Toward the Chord", bool),
    p!(at "Ellipse Tool Options", "keepEllipseAnchorsLive", "General", "Options", "Keep Ellipses with Other Anchor Counts Live", bool),
    p!(at "Paintbrush Tool Options", "paintbrushClickDrawsDot", "General", "Options", "Paintbrush Click Draws a Dot", bool),
    p!("repeatOptionsOnMake", "General", "Repeat", "Open Repeat Options After Making a Repeat", bool),
    p!("repeaterLastSettings", "General", "Repeat", "Start New Repeaters From the Last Settings", bool),
    p!(
        at "Repeater panel: Resize Changes Copy Count",
        "repeaterResizeChangesCount",
        "General",
        "Repeat",
        "Resize Repeater Grids by Changing the Copy Count",
        bool
    ),
    p!(
        at "Repeater panel menu",
        "repeaterCreateMode",
        "General",
        "Repeat",
        "Repeater Create Mode",
        choice(&[("largest", "Create in Largest Object"), ("first", "Create in First Selected"), ("all", "Create from All Selected")])
    ),
    p!("usePreciseCursors", "General", "Options", "Use Precise Cursors", bool),
    p!("showToolTips", "General", "Options", "Show Tool Tips", bool),
    p!("showToolCards", "General", "Options", "Show Tool Cards", bool),
    p!("searchFindsSettings", "General", "Options", "Search Commands Also Finds Settings Inside Panels and Dialogs", bool),
    p!("showExternalScriptWarning", "General", "Options", "Show External Script Warning", bool),
    p!("runStartupScripts", "General", "Options", "Run Startup Scripts", bool),
    p!("antiAliasedArtwork", "General", "Options", "Anti-Aliased Artwork", bool),
    p!("showContourGradient", "General", "Gradients", "Show Contour Gradient Type", bool),
    p!("radialRepeatCenterHandle", "General", "Repeat", "Show a Center Handle on Radial Repeats", bool),
    p!("repeaterReleaseSelectsShapes", "General", "Repeat", "Select Only the Shapes When Releasing a Repeater", bool),
    p!("selectSameTintPercent", "General", "Options", "Select Same Tint %", bool),
    p!("showHomeScreen", "General", "Options", "Show the Home Screen When No Documents Are Open", bool),
    p!("actionStudioAutoRecord", "General", "Options", "Start Action Studio Recording Automatically", bool),
    p!("newDocumentClipboardPreset", "General", "New Document", "Offer a Clipboard Preset Sized to Copied Art", bool),
    p!("usePreviewBounds", "General", "Options", "Use Preview Bounds", bool),
    p!(
        at "Control bar with a key object: Transform Each",
        "transformKeyObjectEach",
        "General",
        "Options",
        "Transform Each with Key Object",
        bool
    ),
    p!("alignOpticalCenters", "General", "Options", "Align by Optical Center", bool),
    p!("alignOutsideEdges", "General", "Options", "Show Outside Edge Align Buttons", bool),
    p!("alignPushTogether", "General", "Options", "Show Push Together Buttons", bool),
    p!("displayPrintSize", "General", "Options", "Display Print Size at 100% Zoom", bool),
    p!("doubleClickToIsolate", "General", "Options", "Double-Click to Isolate", bool),
    p!("showClippedArtInIsolation", "General", "Options", "Show Clipped Art in Isolation Mode", bool),
    p!(
        "isolateActiveLayerWhenNothingSelected",
        "General",
        "Options",
        "Enter Isolation Mode Isolates the Active Layer When Nothing Is Selected",
        bool
    ),
    p!("ungroupKeepsClippingMasks", "General", "Options", "Ungroup Keeps Clipping Masks", bool),
    p!("transformPatternTiles", "General", "Options", "Transform Pattern Tiles", bool),
    p!("scaleCorners", "General", "Options", "Scale Corners", bool),
    p!("scaleStrokes", "General", "Options", "Scale Strokes & Effects", bool),
    p!("scaleSymbolArtStrokes", "General", "Options", "Scale Strokes in Symbol Instances", bool),
    p!("trimInnerStrokeLobes", "General", "Options", "Trim Inner Stroke Lobes on Tight Curves", bool),
    p!("transformAgainFollowsHistory", "General", "Options", "Transform Again Follows Undo History", bool),
    p!(
        at "3D and Materials panel: Trace Strokes as Single Lines",
        "wireframesTraceStrokesAsLines",
        "General",
        "Options",
        "Expand as Wireframes Traces Strokes as Single Lines",
        bool
    ),
    p!("zoomWithMouseWheel", "General", "Options", "Zoom with Mouse Wheel", bool),
    p!("ctrlWheelScrollsSideways", "General", "Options", "Scroll Sideways with Cmd/Ctrl + Wheel", bool),
    p!("altSelectsMenuBar", "General", "Options", "Alt Key Selects the Menu Bar", bool),
    p!("scrubNumericFields", "General", "Options", "Scrub Numeric Fields by Dragging", bool),
    p!("wholeInkPercents", "General", "Options", "Show CMYK and Gray Percents as Whole Numbers", bool),
    p!("showSelectionCountInControlBar", "General", "Options", "Show Selection Count in Control Bar", bool),
    p!("trackpadRotateView", "General", "Options", "Trackpad Gesture to Rotate View", bool),
    p!("rotatedViewCrossGuide", "General", "Options", "Show Cross Guide While Rotating View", bool),
    p!("panWithSpaceWithoutClick", "General", "Options", "Pan Without Clicking While Holding Space", bool),
    p!("holdToolKeys", "General", "Options", "Hold a Tool Shortcut to Use the Tool Temporarily", bool),
    p!("holdShortcuts", "General", "Options", "Hold Shortcuts", bool),
    p!("keyHoldDelay", "General", "Options", "Hold Shortcut Delay", num(0.2, 1.0, "s")),
    p!("escapeDeselects", "General", "Options", "Escape Deselects", bool),
    p!("boundingBoxWhileMovingAndDrawing", "General", "Options", "Show Bounding Box While Moving and Drawing", bool),
    p!("boundingBoxStaysSquare", "General", "Options", "Keep Bounding Box Square to the Page", bool),
    // Selection & Anchor Display
    p!("selectionTolerance", "Selection & Anchor Display", "Selection", "Tolerance", num(1.0, 8.0, "px")),
    p!(
        "marqueeSelection",
        "Selection & Anchor Display",
        "Selection",
        "Marquee Selection",
        choice(&[("touching", "Touching"), ("enclosed", "Fully Enclosed"), ("directional", "Drag Direction")])
    ),
    p!("objectSelectionByPathOnly", "Selection & Anchor Display", "Selection", "Object Selection by Path Only", bool),
    p!("selectBlendsAndEnvelopesByArt", "Selection & Anchor Display", "Selection", "Select Blends and Envelopes by Artwork", bool),
    p!("selectInsideUnfilledShapes", "Selection & Anchor Display", "Selection", "Select Inside Unfilled Shapes", bool),
    p!("selectNewlyDrawnObjects", "Selection & Anchor Display", "Selection", "Select Newly Drawn Objects", bool),
    p!(
        always "Shift+Alt+Click with the Scissors tool",
        "scissorsCutWidthProfile",
        "Selection & Anchor Display",
        "Selection",
        "Cut Width Profiles with Scissors (Shift+Alt)",
        bool
    ),
    p!("selectWidthEditedPaths", "Selection & Anchor Display", "Selection", "Select Paths Edited with Width Tool", bool),
    p!(
        at "Control bar with the Width tool: Start Arrow",
        "widthToolStartArrow",
        "Selection & Anchor Display",
        "Selection",
        "Show a Start Arrow with the Width Tool",
        bool
    ),
    p!("highlightSimilarObjects", "Selection & Anchor Display", "Selection", "Highlight Similar Objects", bool),
    p!("snapToPointTolerance", "Selection & Anchor Display", "Selection", "Snap to Point", num(1.0, 8.0, "px")),
    p!("ctrlClickSelectsBehind", "Selection & Anchor Display", "Selection", "Cmd/Ctrl-Click to Select Objects Behind", bool),
    p!(
        "keepDrawingToolDuringSelectionHold",
        "Selection & Anchor Display",
        "Selection",
        "Switch Selection Tools Keeps the Drawing Tool During a Cmd/Ctrl Hold",
        bool
    ),
    p!("zoomToSelection", "Selection & Anchor Display", "Selection", "Zoom to Selection", bool),
    p!(
        "arrowKeysNudgeAfterLayersClick",
        "Selection & Anchor Display",
        "Selection",
        "Arrow Keys Nudge Artwork After a Click in the Layers Panel",
        bool
    ),
    p!("moveLockedWithArtboard", "Selection & Anchor Display", "Selection", "Move Locked and Hidden Artwork with Artboard", bool),
    p!("reshapeKeepsHandleAngles", "Selection & Anchor Display", "Selection", "Keep Handle Angles When Reshaping Segments", bool),
    p!("reshapeBendsNearPointer", "Selection & Anchor Display", "Selection", "Bend Segments Most Near the Pointer", bool),
    p!("cmdDragScalesHandles", "Selection & Anchor Display", "Selection", "Cmd/Ctrl-Drag Scales Both Handles in Proportion", bool),
    p!("arrowKeysMoveHandles", "Selection & Anchor Display", "Selection", "Arrow Keys Move Selected Handles", bool),
    p!("altDragKeepsCopy", "Selection & Anchor Display", "Selection", "Alt-Drag Keeps the Copy When Alt Is Released First", bool),
    p!("reflectDragDrawsAxis", "Selection & Anchor Display", "Selection", "Draw the Reflect Axis with One Drag", bool),
    p!("anchorSize", "Selection & Anchor Display", "Anchor Points, Handle, and Bounding Box Display", "Anchor Size", int(1, 7)),
    p!(
        "handleStyle",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Handle Style",
        choice(&[("solid", "Solid"), ("hollow", "Hollow"), ("large", "Large")])
    ),
    p!(
        "highlightAnchorsOnHover",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Highlight Anchors on Mouse Over",
        bool
    ),
    p!(
        "highlightNearestScissorsCut",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Highlight Nearest Scissors Cut Point",
        bool
    ),
    p!(
        "showHandlesMultipleAnchors",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Show Handles When Multiple Anchors Are Selected",
        bool
    ),
    p!(
        "hideAnchorsWithSelectionAndShapeTools",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Hide Anchor Points with the Selection and Shape Tools",
        bool
    ),
    p!(
        "markPathStart",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Mark the First Anchor of Selected Paths",
        bool
    ),
    p!(
        "hideCornerWidgetAbove",
        "Selection & Anchor Display",
        "Anchor Points, Handle, and Bounding Box Display",
        "Hide Corner Widget for Angles Greater Than",
        num(0.0, 180.0, "°")
    ),
    p!("penRubberBand", "Selection & Anchor Display", "Enable Rubber Band for", "Pen Tool", bool),
    p!("curvatureRubberBand", "Selection & Anchor Display", "Enable Rubber Band for", "Curvature Tool", bool),
    // Type
    p!("typeSizeIncrement", "Type", "", "Size/Leading", len(0.001, 1296.0, Type)),
    p!("trackingIncrement", "Type", "", "Tracking", num(1.0, 1000.0, "/1000 em")),
    p!("baselineShiftIncrement", "Type", "", "Baseline Shift", len(0.001, 1296.0, Type)),
    p!("showEastAsianOptions", "Type", "Language Options", "Show East Asian Options", bool),
    p!("showIndicOptions", "Type", "Language Options", "Show Indic Options", bool),
    p!("warichuPreview", "Type", "Language Options", "Preview Warichu Settings as Values Change", bool),
    p!("typeSelectionByPathOnly", "Type", "Options", "Type Object Selection by Path Only", bool),
    p!("fontNamesInEnglish", "Type", "Options", "Show Font Names in English", bool),
    p!("autoSizeAreaType", "Type", "Options", "Auto Size New Area Type", bool),
    p!("keepPointTypeInPlace", "Type", "Options", "Keep Point Type in Place When Changing Alignment", bool),
    p!("fontPreview", "Type", "Options", "Enable In-Menu Font Previews", bool),
    p!("fontSamplesOnWhite", "Type", "Options", "Show Samples on White", bool),
    p!("fontPreviewSize", "Type", "Options", "Font Preview Size", choice(&[("small", "Small"), ("medium", "Medium"), ("large", "Large")])),
    p!("recentFontsCount", "Type", "Options", "Number of Recent Fonts", int(1, 15)),
    p!("missingGlyphProtection", "Type", "Options", "Enable Missing Glyph Protection", bool),
    p!("highlightAlternateGlyphs", "Type", "Options", "Highlight Alternate Glyphs", bool),
    p!("showCharacterAlternates", "Type", "Options", "Show Character Alternates", bool),
    p!("highlightSubstitutedFonts", "Type", "Options", "Highlight Substituted Fonts", bool),
    p!("invertTextSelection", "Type", "Options", "Invert Colors Under Selected Text", bool),
    p!("placeholderText", "Type", "Options", "Fill New Type Objects With Placeholder Text", bool),
    p!("typedLists", "Type", "Options", "Start Lists From Typed Markers", bool),
    p!("fontsFolder", "Type", "Options", "Additional Fonts Folder", text),
    p!("loadDocumentFonts", "Type", "Options", "Load Fonts From the Document's Fonts Folder", bool),
    // Units
    p!("unitsGeneral", "Units", "", "General", choice(UNITS)),
    p!("unitsStroke", "Units", "", "Stroke", choice(UNITS)),
    p!("unitsType", "Units", "", "Type", choice(TYPE_UNITS)),
    p!("unitsAsianType", "Units", "", "East Asian Type", choice(EAST_ASIAN_UNITS)),
    p!("numbersWithoutUnitsArePoints", "Units", "", "Numbers Without Units Are Points", bool),
    p!("transformUnitSteps", "Units", "", "Smaller Steps for X, Y, W and H in Large Units", bool),
    p!("sizeUnitMenu", "Units", "", "Right-Click W or H to Choose a Unit", bool),
    p!("dimensionOptionsPerDocument", "Units", "", "Keep Dimension Tool Options with Each Document", bool),
    p!("identifyObjectsBy", "Units", "", "Identify Objects By", choice(&[("objectName", "Object Name"), ("xmlId", "XML ID")])),
    // Guides & Grid
    p!("guideColor", "Guides & Grid", "Guides", "Guide Color", color),
    p!("guideStyle", "Guides & Grid", "Guides", "Guide Style", choice(LINE_STYLE)),
    p!("lockGuidesByDefault", "Guides & Grid", "Guides", "Lock Guides by Default", bool),
    p!("cmdRulerDragArtboardGuides", "Guides & Grid", "Guides", "Artboard Guides with Cmd/Ctrl + Ruler Drag", bool),
    p!("gridColor", "Guides & Grid", "Grid", "Grid Color", color),
    p!("gridStyle", "Guides & Grid", "Grid", "Grid Style", choice(LINE_STYLE)),
    p!("snapKeyboardNudgesToGrid", "Guides & Grid", "Grid", "Snap Keyboard Nudges to Grid", bool),
    p!("gridlineEvery", "Guides & Grid", "Grid", "Gridline Every", len(1.0, 16383.0, General)),
    p!("gridSubdivisions", "Guides & Grid", "Grid", "Subdivisions", int(1, 1000)),
    p!("gridsInBack", "Guides & Grid", "Grid", "Grids in Back", bool),
    p!("showPixelGrid", "Guides & Grid", "Grid", "Show Pixel Grid Above 600% Zoom", bool),
    // Smart Guides
    p!("smartGuideColor", "Smart Guides", "Display Options", "Smart Guide Color", color),
    p!("alignmentGuides", "Smart Guides", "Display Options", "Alignment Guides", bool),
    p!("objectHighlighting", "Smart Guides", "Display Options", "Object Highlighting", bool),
    p!("transformToolsGuides", "Smart Guides", "Display Options", "Transform Tools", bool),
    p!("constructionGuides", "Smart Guides", "Display Options", "Construction Guides", bool),
    p!("constructionAngles", "Smart Guides", "Display Options", "Construction Guide Angles", choice(CONSTRUCTION_ANGLES)),
    p!("typePathAngleTicks", "Smart Guides", "Display Options", "Angle Ticks for Type on a Path", bool),
    p!("anchorPathLabels", "Smart Guides", "Display Options", "Anchor/Path Labels", bool),
    p!("measurementLabels", "Smart Guides", "Display Options", "Measurement Labels", bool),
    p!(
        always "holding Shift or Alt over a curve with the Measure & Inspect tool",
        "measureCurveNormals",
        "Smart Guides",
        "Measure & Inspect",
        "Show Curve Normals",
        bool
    ),
    p!(
        at "Measure & Inspect Tool Options: Curve Normal Divisions",
        "measureCurveNormalDivisions",
        "Smart Guides",
        "Measure & Inspect",
        "Curve Normal Divisions",
        int(DIVISIONS_RANGE.0 as i64, DIVISIONS_RANGE.1 as i64)
    ),
    p!("spacingGuides", "Smart Guides", "Display Options", "Spacing Guides", bool),
    p!("drawingSpacingGuides", "Smart Guides", "Display Options", "Drawing Spacing Guides", bool),
    p!("distanceGuides", "Smart Guides", "Display Options", "Invoke Distance Guides", bool),
    p!("rotationAngleTicks", "Smart Guides", "Display Options", "Angle Ticks While Rotating", bool),
    p!("rotationCtrlAxisLock", "Smart Guides", "Display Options", "Ctrl Locks the Rotation Line to an Axis", bool),
    p!("rotationTickStep", "Smart Guides", "Display Options", "Angle Tick Step", num(rotation_step::MIN, rotation_step::MAX, "°")),
    p!("rotationShiftStep", "Smart Guides", "Display Options", "Shift Step While Rotating", num(rotation_step::MIN, rotation_step::MAX, "°")),
    p!("rotationLevelGuides", "Smart Guides", "Display Options", "Level Guides While Rotating", bool),
    p!("snapToLastLocation", "Smart Guides", "Display Options", "Snap to Last Location", bool),
    p!("snapMovedNearest", "Smart Guides", "Display Options", "Snap Moved Objects by Nearest Point", bool),
    p!("allowSnapping", "Smart Guides", "", "Allow Snapping", bool),
    p!(at "Snapping menu: Mark Size Reference and Clear Size Reference", "snapToSizeReference", "Smart Guides", "", "Snap to Size Reference", bool),
    p!("snapToSlices", "Smart Guides", "", "Snap to Slices", bool),
    p!("forceSnapToGrid", "Smart Guides", "", "Force Snap to Grid", bool),
    p!("preferSnapTargetsOverGrid", "Smart Guides", "", "Prioritize Snap Targets Over Grid", bool),
    p!("snappingTolerance", "Smart Guides", "", "Snapping Tolerance", num(0.0, 40.0, "pt")),
    p!("snapTangent", "Smart Guides", "Geometric Guides", "Snap to Tangent", bool),
    p!("snapMovedTangent", "Smart Guides", "Geometric Guides", "Snap Moved Objects Tangent to Paths", bool),
    p!("snapPerpendicular", "Smart Guides", "Geometric Guides", "Snap to Perpendicular", bool),
    p!("snapActiveArtboardOnly", "Smart Guides", "Snapping Scope", "Snap Only to the Active Artboard", bool),
    p!("snapIsolatedGroupOnly", "Smart Guides", "Snapping Scope", "Snap Only Inside the Isolated Group", bool),
    // Slices
    p!("showSliceNumbers", "Slices", "", "Show Slice Numbers", bool),
    p!("sliceLineColor", "Slices", "", "Slice Line Color", color),
    // Hyphenation
    p!(
        "hyphenationLanguage",
        "Hyphenation",
        "",
        "Default Language",
        choice(&[
            ("en-US", "English: USA"),
            ("en-GB", "English: UK"),
            ("en-CA", "English: Canadian"),
            ("de", "German"),
            ("de-CH", "German: Swiss"),
            ("fr", "French"),
            ("fr-CA", "French: Canadian"),
            ("it", "Italian"),
            ("es", "Spanish"),
            ("ca", "Catalan"),
            ("pt", "Portuguese"),
            ("pt-BR", "Portuguese: Brazilian"),
            ("nl", "Dutch"),
            ("da", "Danish"),
            ("sv", "Swedish"),
            ("fi", "Finnish"),
            ("nb", "Norwegian"),
            ("nn", "Norwegian: Nynorsk"),
            ("is", "Icelandic"),
            ("et", "Estonian"),
            ("lv", "Latvian"),
            ("lt", "Lithuanian"),
            ("pl", "Polish"),
            ("cs", "Czech"),
            ("sk", "Slovak"),
            ("sl", "Slovenian"),
            ("hu", "Hungarian"),
            ("ro", "Romanian"),
            ("el", "Greek"),
            ("uk", "Ukrainian"),
            ("ru", "Russian"),
            ("bg", "Bulgarian"),
            ("sr-Cyrl", "Serbian: Cyrillic"),
            ("sr-Latn", "Serbian: Latin"),
            ("hr", "Croatian"),
            ("tr", "Turkish"),
            ("ja", "Japanese"),
            ("zh", "Chinese"),
            ("hi", "Hindi"),
            ("mr", "Marathi"),
            ("gu", "Gujarati"),
            ("bn", "Bengali"),
            ("pa", "Punjabi"),
            ("ta", "Tamil"),
            ("te", "Telugu"),
            ("kn", "Kannada"),
            ("ml", "Malayalam"),
            ("or", "Odia"),
            ("as", "Assamese"),
            ("sa", "Sanskrit"),
            ("ur", "Urdu"),
            ("ne", "Nepali"),
            ("kok", "Konkani"),
            ("sd", "Sindhi"),
            ("mai", "Maithili"),
            ("bho", "Bhojpuri"),
            ("ks", "Kashmiri: Arabic"),
            ("ks-Deva", "Kashmiri: Devanagari")
        ])
    ),
    p!("hyphenationExceptions", "Hyphenation", "", "Exceptions", text),
    // Plug-ins & Scratch Disks
    p!("pluginsFolder", "Plug-ins & Scratch Disks", "Plug-ins", "Additional Plug-ins Folder", text),
    p!("pluginZipArchives", "Plug-ins & Scratch Disks", "Plug-ins", "Look Inside ZIP Archives", bool),
    // The instructions each object filter run gets: Large gives at least 250 M besides those for each byte of input.
    p!(
        "pluginInstructionBudget",
        "Plug-ins & Scratch Disks",
        "Plug-ins",
        "Plug-in Instruction Budget",
        choice(&[("normal", "Normal"), ("large", "Large")])
    ),
    p!("scratchPrimary", "Plug-ins & Scratch Disks", "Scratch Disks", "Primary", text),
    p!("scratchSecondary", "Plug-ins & Scratch Disks", "Scratch Disks", "Secondary", text),
    // User Interface
    p!(
        "uiBrightness",
        "User Interface",
        "",
        "Brightness",
        choice(&[("dark", "Dark"), ("mediumDark", "Medium Dark"), ("mediumLight", "Medium Light"), ("light", "Light")])
    ),
    p!("uiColorScheme", "User Interface", "", "Color Scheme", choice(&[("modern", "Modern"), ("classic", "Classic")])),
    p!("uiContrast", "User Interface", "", "Contrast", choice(&[("standard", "Standard"), ("high", "High"), ("system", "System")])),
    p!("panelDividers", "User Interface", "", "Panel Dividers", choice(&[("gray", "Gray"), ("tint", "Accent Tint"), ("glow", "Accent Glow")])),
    p!("underlinePanelLabels", "User Interface", "", "Underline Labels That Open a Panel", bool),
    p!(
        "uiAccent",
        "User Interface",
        "",
        "Accent Color",
        choice(&[("coral", "Coral"), ("blue", "Blue"), ("violet", "Violet"), ("green", "Green"), ("amber", "Amber"), ("pink", "Pink")])
    ),
    p!(
        "canvasColor",
        "User Interface",
        "",
        "Canvas Color",
        choice(&[
            ("matchUi", "Match User Interface Brightness"),
            ("white", "White"),
            ("lightGray", "Light Gray"),
            ("mediumGray", "Medium Gray"),
            ("darkGray", "Dark Gray")
        ])
    ),
    p!("showArtboardShadows", "User Interface", "", "Show Artboard Shadows", bool),
    p!("autoCollapseIconPanels", "User Interface", "", "Auto-Collapse Iconic Panels", bool),
    p!("taskBarPaintPopover", "User Interface", "", "Task Bar Fill and Stroke Popovers", bool),
    p!("hideStatusBarSnapping", "User Interface", "", "Hide Snapping Controls in the Status Bar", bool),
    p!("showStatusBarTimings", "User Interface", "", "Show Render Times in the Status Bar", bool),
    p!("hidePropertiesSnapOptions", "User Interface", "", "Hide Snap Options in the Properties Panel", bool),
    p!(at "Swatches panel menu", "swatchGroupFolders", "User Interface", "", "Open Swatch Color Groups as Folders", bool),
    p!("toolGroupLabels", "User Interface", "", "Show Tool Group Labels", bool),
    p!("toolStripsInRow", "User Interface", "", "Torn-Off Tool Groups in a Row", bool),
    p!("addToolSubmenus", "User Interface", "", "Add Tool… Menu in Submenus", bool),
    p!("uiToolIcons", "User Interface", "", "Tool Icons", choice(&[("current", "Current"), ("classic", "Classic")])),
    p!("toolIconSize", "User Interface", "", "Tool Icon Size", choice(&[("regular", "Regular"), ("large", "Large"), ("extraLarge", "Extra Large")])),
    p!("openDocumentsAsTabs", "User Interface", "", "Open Documents As Tabs", bool),
    p!("largeTabs", "User Interface", "", "Large Tabs", bool),
    p!("compactTabs", "User Interface", "", "Compact Tabs", bool),
    p!("regularWidthTabTitles", "User Interface", "", "Regular-Width Tab Titles", bool),
    p!("menuToggleCheckmarks", "User Interface", "Menus", "Use Checkmarks for Menu Toggles", bool),
    p!("windowPanelsInOneList", "User Interface", "Menus", "Show All Panels in One List", bool),
    p!("systemTitleBar", "User Interface", "", "System Title Bar", bool),
    p!("appTitleBar", "User Interface", "", "VectorCraft Title Bar on Every Desktop", bool),
    p!("uiScaling", "User Interface", "UI Scaling", "Scale", num(0.75, 2.0, "×")),
    p!("scaleCursorWithUi", "User Interface", "UI Scaling", "Scale Cursor Proportional to UI", bool),
    p!(at "Isolation mode bar", "isolationDimOpacity", "User Interface", "Options", "Dim Others in Isolation Mode", num(0.0, 100.0, "%")),
    // `auto` or a language code the shell registers (`zh-hant`); the shell shows it as a dropdown.
    p!("interfaceLanguage", "User Interface", "Language", "Language", text),
    p!(
        "uiDirection",
        "User Interface",
        "Language",
        "Direction",
        choice(&[("language", "Language"), ("ltr", "Left to Right"), ("rtl", "Right to Left")])
    ),
    // Performance
    p!("gpuPerformance", "Performance", "GPU Performance", "GPU Performance", bool),
    p!("animatedZoom", "Performance", "GPU Performance", "Animated Zoom", bool),
    p!("gpuPreference", "Performance", "GPU Performance", "Graphics Processor", choice(GPU_PREFERENCES)),
    // Read by the desktop app at startup: the window presents without vsync, capped at 240 fps (#6013).
    p!("lowLatencyDrawing", "Performance", "GPU Performance", "Low-Latency Drawing", bool),
    p!("historyStates", "Performance", "", "History States", int(5, 1000)),
    p!("realTimeDrawing", "Performance", "", "Real-Time Drawing and Editing", bool),
    // -1: automatic (the Preferences window's Automatic Render Threads box); 0: no worker threads.
    p!("renderThreads", "Performance", "", "Render Threads", int(-1, 64)),
    p!("linuxDisplayServer", "Performance", "", "Linux Display Server", choice(LINUX_DISPLAY_SERVERS)),
    p!("monitorProfileDisplay", "Performance", "", "Use Monitor Profile for Canvas", bool),
    // File Handling
    p!("backgroundSave", "File Handling", "", "Enable Background Save", bool),
    p!("backgroundExport", "File Handling", "", "Enable Background Export", bool),
    p!("exportAsRasterOptions", "File Handling", "", "Show Raster Options in Export As", bool),
    p!(
        at "Export for Screens: More Options",
        "exportForScreensExtended",
        "File Handling",
        "",
        "Export for Screens: Show Extended Options",
        bool
    ),
    p!(
        at "File › Export Selection as Multiple Assets…",
        "exportSelectionPerObject",
        "File Handling",
        "",
        "Export Selection: One Asset Per Object",
        bool
    ),
    p!("warnTypeOverArtboardEdge", "File Handling", "", "Warn When Type Runs Over an Artboard's Edge", bool),
    p!("autosaveRecovery", "File Handling", "Data Recovery", "Automatically Save Recovery Data", bool),
    p!("autosaveInterval", "File Handling", "Data Recovery", "Save Every", int(1, 60)),
    p!("recoveryFolder", "File Handling", "Data Recovery", "Recovery Folder", text),
    p!("recoveryOffForComplex", "File Handling", "Data Recovery", "Turn Off Data Recovery for Complex Documents", bool),
    p!("saveToFileAutomatically", "File Handling", "Files", "Save Changes to File Automatically", bool),
    p!("saveToFileInterval", "File Handling", "Files", "Save to File Every", int(1, 60)),
    p!("recentFilesCount", "File Handling", "Files", "Number of Recent Files to Display", int(0, 30)),
    p!("lowResProxyEps", "File Handling", "Files", "Use Low Resolution Proxy for Linked EPS", bool),
    p!("pdfImportEmbeddedFonts", "File Handling", "Files", "Use Fonts Embedded in Imported PDFs", bool),
    p!("svgImportStandardSizing", "File Handling", "Files", "Use Standard Sizing When Opening SVG Files", bool),
    p!("smoothBitmaps", "File Handling", "Files", "Display Bitmaps as Anti-Aliased Images", bool),
    p!("antiAliasedBitmaps", "File Handling", "Files", "Display Bitmaps as Anti-Aliased Images in Pixel Preview", bool),
    p!(
        "updateLinks",
        "File Handling",
        "Files",
        "Update Links",
        choice(&[("automatically", "Automatically"), ("manually", "Manually"), ("askWhenModified", "Ask When Modified")])
    ),
    p!("pdfTextAs", "File Handling", "Files", "Import PDF Text As", choice(&[("text", "Editable"), ("outlines", "Outlines")])),
    p!("pdfTextAsForAi", "File Handling", "Files", "Apply PDF Text Preference to AI Files", bool),
    // Clipboard Handling
    p!("copyAsSvg", "Clipboard Handling", "On Copy", "Include SVG Code", bool),
    p!("copyAsPdf", "Clipboard Handling", "On Copy", "Include PDF", bool),
    p!("copyAicb", "Clipboard Handling", "On Copy", "Legacy Vector Clipboard (No Transparency)", bool),
    p!(
        "aicbMode",
        "Clipboard Handling",
        "On Copy",
        "Legacy Vector Clipboard",
        choice(&[("preservePaths", "Preserve Paths"), ("preserveAppearance", "Preserve Appearance and Overprints")])
    ),
    p!(
        "pasteTextFormatting",
        "Clipboard Handling",
        "On Paste",
        "When Pasting Text",
        choice(&[("keep", "Keep Formatting"), ("plain", "Keep Plain Text")])
    ),
    // Appearance of Black
    p!("blackOnScreen", "Appearance of Black", "", "On Screen", choice(BLACK)),
    p!("blackOutput", "Appearance of Black", "", "Printing / Exporting", choice(BLACK_OUT)),
    // Devices
    p!("touchWorkspace", "Devices", "", "Enable Touch Workspace", bool),
    p!("touchGestures", "Devices", "", "Enable Touch Gestures", bool),
    // Graphic Styles panel menu
    p!("overrideCharColor", "Type", "Graphic Styles", "Graphic Styles Override Character Color", bool),
    // Object → Pattern → Tile Edge Color
    p!("patternTileEdgeColor", "Guides & Grid", "Pattern Editing", "Tile Edge Color", color),
    p!("transparencyGridByDefault", "Guides & Grid", "Transparency Grid", "Show Transparency Grid by Default", bool),
    p!("transparencyGridOverride", "Guides & Grid", "Transparency Grid", "Override Per-Document Transparency Grid Settings", bool),
    p!(
        "transparencyGridSize",
        "Guides & Grid",
        "Transparency Grid",
        "Grid Size",
        choice(&[("small", "Small"), ("medium", "Medium"), ("large", "Large")])
    ),
    p!("transparencyGridColor1", "Guides & Grid", "Transparency Grid", "Grid Color 1", color),
    p!("transparencyGridColor2", "Guides & Grid", "Transparency Grid", "Grid Color 2", color),
    // Object → Create Trim Marks, Effect → Crop Marks
    p!("japaneseCropMarks", "General", "Options", "Use Japanese Crop Marks", bool),
    // Appearance panel menu
    p!("newArtBasic", "General", "Appearance Panel", "New Art Has Basic Appearance", bool),
    // File Handling (continued)
    p!("templatesFolder", "File Handling", "Files", "Templates Folder", text),
    // Off: raster images open in PhotoCraft where it is installed (#5236).
    p!("editOriginalSystemDefaults", "File Handling", "Files", "Use System Defaults for Edit Original", bool),
    p!("appendConverted", "File Handling", "Files", "Mark Older Files as [Converted] When Opened", bool),
    // Native saves (`document.save {compress}`)
    p!("useCompression", "File Handling", "Files", "Use Compression", bool),
    // Windows: carried to the Explorer thumbnail handler by the desktop app
    p!("explorerAppIcon", "File Handling", "Files", "Show App Icon Instead of Artwork in File Explorer", bool),
    // Web: files the hosting page opens (`vectorcraft:open`, `window.vectorcraft.openFile`)
    p!("hostSaveInPlace", "File Handling", "Files", "Save Files Opened by the Host Page Back Under Their Name", bool),
    // The W/H link of the Transform panel, the Properties panel and the Control bar
    p!("constrainProportions", "General", "Transform Panel", "Constrain Width and Height Proportions", bool),
    p!("singleCornerRadius", "General", "Transform Panel", "Single Corner Radius", bool),
    // The Transform panel menu: what the panel transforms (`default`: as General › Transform
    // Pattern Tiles, until a choice in the menu), and symbols' registration point
    p!(
        "transformPanelPatterns",
        "General",
        "Transform Panel",
        "Transform",
        choice(&[("default", "Default"), ("object", "Transform Object Only"), ("pattern", "Transform Pattern Only"), ("both", "Transform Both")])
    ),
    p!("useRegistrationPointForSymbol", "General", "Transform Panel", "Use Registration Point for Symbol", bool),
    // The Transform panel menu: drawing a shape shows the panel.
    p!("showOnShapeCreation", "General", "Transform Panel", "Show on Shape Creation", bool),
    // The Align panel menu's Align to Glyph Bounds: Align and Distribute measure type by its glyphs' ink.
    p!("alignGlyphBoundsPoint", "Type", "Align to Glyph Bounds", "Point Text", bool),
    p!("alignGlyphBoundsArea", "Type", "Align to Glyph Bounds", "Area Text", bool),
    // The bounding box and the Transform panel measure point type by its glyphs' ink (also in the Transform panel menu).
    p!("typeGlyphBounds", "Type", "Glyph Bounds", "Measure Type by Glyph Bounds", bool),
    // Artboard Options › Global: the canvas darkens the area outside the artboards while the Artboard tool is active.
    p!("fadeRegionOutsideArtboard", "General", "Artboard Options", "Fade Region Outside Artboard", bool),
    p!("artboardUpdateWhileDragging", "General", "Artboard Options", "Update While Dragging", bool),
    p!(
        "convertToArtboardsOffset",
        "General",
        "Artboard Options",
        "Convert to Artboards Offset",
        len(CONVERT_TO_ARTBOARDS_OFFSET_RANGE.0, CONVERT_TO_ARTBOARDS_OFFSET_RANGE.1, General)
    ),
    // The Artboards panel: a plain click on a row also chooses the Artboard tool.
    p!("artboardsPanelSelectsTool", "General", "Artboards Panel", "Artboards Panel Click Selects the Artboard Tool", bool),
];

pub fn spec(key: &str) -> Option<&'static PrefSpec> {
    PREF_SPECS.iter().find(|s| s.key == key)
}

/// Preferences kept as one object with a command of their own instead of [`PREF_SPECS`] rows (they
/// aren't in the Preferences dialog): the Eyedropper Options (`eyedropper.setOptions`), the
/// Perspective Grid Options (`perspective.widget.options`), the Pathfinder Options
/// (`object.pathfinder.options`), the Snap to Glyph options (`view.snapToGlyph.options`) and the
/// Pixel Snapping Options (`view.snapToPixel.options`). `prefs.get` and `prefs.set` take them by key
/// (a partial object updates what it names) and `prefs.reset` without a category resets them.
pub const PREF_GROUPS: &[&str] = &["eyedropper", "perspectiveWidget", "pathfinder", "glyphSnap", "pixelSnap"];

/// Validate a value for preference group `key` against `current`.
fn validate_group(key: &str, current: &Value, v: &Value) -> std::result::Result<Value, String> {
    if !v.is_object() {
        return Err(format!("`{key}` must be an object"));
    }
    match key {
        "eyedropper" => {
            let cur: super::EyedropperOptions = serde_json::from_value(current.clone()).unwrap_or_default();
            cur.merged(v).map(|o| json!(o))
        }
        "pathfinder" => {
            let cur: super::PathfinderOptions = serde_json::from_value(current.clone()).unwrap_or_default();
            cur.merged(v).map(|o| json!(o))
        }
        "glyphSnap" => {
            let cur: vectorcraft_tools::GlyphSnap = serde_json::from_value(current.clone()).unwrap_or_default();
            cur.merged(v).map(|o| json!(o))
        }
        "pixelSnap" => {
            let cur: vectorcraft_tools::PixelSnap = serde_json::from_value(current.clone()).unwrap_or_default();
            cur.merged(v).map(|o| json!(o))
        }
        "perspectiveWidget" => {
            let mut merged = current.clone();
            if let (Some(o), Some(p)) = (merged.as_object_mut(), v.as_object()) {
                o.extend(p.clone());
            }
            serde_json::from_value::<vectorcraft_tools::distort::perspective::widget::WidgetOptions>(merged)
                .map(|o| json!(o))
                .map_err(|e| e.to_string())
        }
        _ => Err(format!("unknown preference `{key}`")),
    }
}

/// Validate (and normalize) a value for `key`. Numbers may be given as strings; booleans as
/// "true"/"false"; choices by value or label (case-insensitive).
pub fn validate(key: &str, v: &Value) -> std::result::Result<Value, String> {
    let sp = spec(key).ok_or_else(|| format!("unknown preference `{key}`"))?;
    let num =
        || v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches(|c: char| c.is_alphabetic() || c == '°').trim().parse().ok()));
    match sp.kind {
        PrefKind::Bool => match v {
            Value::Bool(b) => Ok(json!(b)),
            Value::String(s) if s == "true" || s == "false" => Ok(json!(s == "true")),
            _ => Err(format!("`{key}` must be true or false")),
        },
        PrefKind::Num { min, max, .. } => in_range(key, num(), min, max),
        PrefKind::Length { min, max, .. } => in_range(key, v.as_f64().or_else(|| v.as_str().and_then(|s| Unit::Points.parse(s))), min, max),
        PrefKind::Int { min, max } => match num() {
            Some(x) if x.fract() == 0.0 && (min as f64..=max as f64).contains(&x) => Ok(json!(x as i64)),
            Some(x) => Err(format!("`{key}` must be a whole number between {min} and {max} (got {x})")),
            None => Err(format!("`{key}` must be a whole number")),
        },
        PrefKind::Choice(opts) => {
            let s = v.as_str().ok_or_else(|| format!("`{key}` must be a string"))?;
            opts.iter()
                .find(|(val, label)| val.eq_ignore_ascii_case(s) || label.eq_ignore_ascii_case(s))
                .map(|(val, _)| json!(val))
                .ok_or_else(|| format!("`{key}` must be one of {}", opts.iter().map(|o| o.0).collect::<Vec<_>>().join(", ")))
        }
        PrefKind::Color => {
            let s = v.as_str().unwrap_or("");
            let hex = s.trim_start_matches('#');
            if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
                Ok(json!(format!("#{}", hex.to_ascii_lowercase())))
            } else {
                Err(format!("`{key}` must be a #rrggbb colour"))
            }
        }
        PrefKind::Text if key == "interfaceLanguage" => {
            let s = v.as_str().map(str::trim).unwrap_or("");
            let ok = !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if ok { Ok(json!(s.to_ascii_lowercase())) } else { Err(format!("`{key}` must be `auto` or a language code such as `en` or `zh-hant`")) }
        }
        PrefKind::Text => match v {
            Value::String(s) => Ok(json!(s)),
            _ => Err(format!("`{key}` must be a string")),
        },
    }
}

/// `x` (`None`: not a number) as the value of number preference `key` in `min..=max`.
fn in_range(key: &str, x: Option<f64>, min: f64, max: f64) -> std::result::Result<Value, String> {
    match x {
        Some(x) if x.is_finite() && (min..=max).contains(&x) => Ok(json!(x)),
        Some(x) => Err(format!("`{key}` must be between {min} and {max} (got {x})")),
        None => Err(format!("`{key}` must be a number")),
    }
}

/// Whether the saved value `v` of preference `key` is a number outside the preference's range. For an options group
/// ([`PREF_GROUPS`]), whether one of its numbers is one that `prefs.set` refuses. Not so for the Hold Shortcut Delay
/// ([`Prefs::key_hold_delay`]) and UI Scaling: what reads those two brings such a number inside the range.
pub fn outside_range(key: &str, v: &Value) -> bool {
    let beyond = |min: f64, max: f64| v.as_f64().is_some_and(|x| !(min..=max).contains(&x));
    let refused = |field: &str| v.get(field).is_some_and(|n| n.is_number() && validate_group(key, &Value::Null, &json!({ (field): n })).is_err());
    match key {
        "keyHoldDelay" | "uiScaling" => false,
        "pathfinder" => refused("precision"),
        "eyedropper" => refused("sampleSize"),
        _ => match spec(key).map(|s| s.kind) {
            Some(PrefKind::Num { min, max, .. } | PrefKind::Length { min, max, .. }) => beyond(min, max),
            Some(PrefKind::Int { min, max }) => beyond(min as f64, max as f64),
            _ => false,
        },
    }
}

/// A check of a folder path: `Err` says why the folder can't be the preference's value.
pub type FolderCheck = fn(&str) -> std::result::Result<(), String>;

/// The check a folder preference with a Choose… button gives a folder before it becomes the
/// preference's value: Data Recovery keeps its copies in its folder, and the Additional Plug-ins
/// Folder is read for plug-ins. `None` for any other preference.
pub fn folder_check(key: &str) -> Option<FolderCheck> {
    match key {
        "recoveryFolder" => Some(writable_folder),
        "pluginsFolder" => Some(plugins_folder),
        _ => None,
    }
}

/// `Ok` when `path` is a folder whose contents can be listed, as the plug-ins in it are found by
/// listing it. A folder outside the automation roots in force is refused before it is looked at.
fn plugins_folder(path: &str) -> std::result::Result<(), String> {
    crate::file_access::check_read(path)?;
    let dir = std::path::Path::new(path);
    if !dir.is_dir() {
        return Err(format!("{path} is not a folder"));
    }
    std::fs::read_dir(dir).map(drop).map_err(|e| format!("Plug-ins can't be loaded from {path}: {e}"))
}

/// `Ok` when `path` is a folder that can be listed and that a folder can be created in, as the
/// recovery store lists its folders there and makes its own: the folder is listed, and an empty
/// folder is made there and removed. A folder that can't be removed again is an error too. A
/// folder outside the automation roots in force is refused before it is looked at.
fn writable_folder(path: &str) -> std::result::Result<(), String> {
    crate::file_access::check_write(path)?;
    crate::file_access::check_read(path)?;
    let dir = std::path::Path::new(path);
    if !dir.is_dir() {
        return Err(format!("{path} is not a folder"));
    }
    let refused = |e: std::io::Error| format!("Data Recovery can't keep copies in {path}: {e}");
    std::fs::read_dir(dir).map_err(refused)?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_nanos());
    let check = dir.join(format!(".vectorcraft-write-check-{}-{nanos}", std::process::id()));
    std::fs::create_dir(&check).map_err(refused)?;
    std::fs::remove_dir(&check).map_err(refused)
}

impl Prefs {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// Set several validated values at once; on any error nothing changes.
    pub fn set_values(&mut self, values: &Map<String, Value>) -> std::result::Result<(), String> {
        let mut obj = self.to_json();
        for (k, v) in values {
            obj[k.as_str()] = if PREF_GROUPS.contains(&k.as_str()) { validate_group(k, &obj[k.as_str()], v)? } else { validate(k, v)? };
        }
        *self = serde_json::from_value(obj).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The folders the app reads (fonts, plug-ins) or writes (Data Recovery copies, the Templates
    /// folder it makes for its dialogs) on its own, with the access each needs.
    fn folders_mut(&mut self) -> [(&'static str, &mut String, &'static [crate::file_access::Access]); 4] {
        use crate::file_access::Access;
        [
            ("fontsFolder", &mut self.fonts_folder, &[Access::Read][..]),
            ("pluginsFolder", &mut self.plugins_folder, &[Access::Read][..]),
            // Data Recovery lists and restores what is in its folder too.
            ("recoveryFolder", &mut self.recovery_folder, &[Access::Write, Access::Read][..]),
            ("templatesFolder", &mut self.templates_folder, &[Access::Write][..]),
        ]
    }

    /// Put back the folders `next` sets in place of these preferences' that the automation roots
    /// in force refuse: automation may only point them inside its roots ([`crate::file_access`]).
    /// → why each was refused, and where the roots found each new folder they allow, its links
    /// followed ([`Prefs::folders_mut`]'s order). Nothing is refused without roots, nor a folder
    /// cleared or kept.
    pub(crate) fn keep_folders(&self, next: &mut Prefs) -> (Vec<String>, [Option<PathBuf>; 4]) {
        let roots = file_access::current();
        self.keep_folders_with(next, |_| roots.clone())
    }

    fn keep_folders_with(&self, next: &mut Prefs, roots_for: impl Fn(&str) -> Option<Arc<AutomationRoots>>) -> (Vec<String>, [Option<PathBuf>; 4]) {
        let mut refused = vec![];
        let mut allowed = [const { None }; 4];
        let mut before = self.clone();
        for (((_, old, _), (key, new, access)), allowed) in before.folders_mut().into_iter().zip(next.folders_mut()).zip(&mut allowed) {
            let folder = new.trim();
            if folder.is_empty() || folder == old.trim() {
                continue;
            }
            let Some(roots) = roots_for(key) else { continue };
            match access.iter().map(|a| roots.check_resolved(folder, *a)).collect::<std::result::Result<Vec<_>, _>>() {
                Ok(found) => *allowed = found.into_iter().next(),
                Err(e) => {
                    refused.push(e);
                    *new = old.clone();
                }
            }
        }
        (refused, allowed)
    }

    /// Record in `next`, which replaces these preferences, whether a confined caller chose its fonts
    /// and plug-ins folders. A new folder set under automation roots is recorded with the place in
    /// `allowed` where they found it ([`Prefs::keep_folders`]). One set without roots lifts an
    /// earlier record, unless `next` holds the record saved with it (the preferences read at
    /// startup). A saved record about another folder leaves the folder confined with no known place.
    /// A folder kept as it was keeps its record, whoever sets the preferences.
    pub(crate) fn note_confined_folders(&self, next: &mut Prefs, allowed: &[Option<PathBuf>; 4]) {
        let note = |old: &str, old_record: &Option<ConfinedFolder>, new: &str, record: &mut Option<ConfinedFolder>, real: &Option<PathBuf>| {
            let folder = new.trim();
            // A request passes on the record these preferences hold: any other was read with `next`.
            let saved = record.take().filter(|r| Some(r) != old_record.as_ref());
            let saved = saved.map(|r| if r.is_for(folder) { r } else { ConfinedFolder::chosen(folder, None) });
            *record = if folder == old.trim() {
                old_record.clone().or(saved)
            } else if saved.is_some() {
                saved
            } else if real.is_some() {
                Some(ConfinedFolder::chosen(folder, real.as_deref()))
            } else {
                old_record.as_ref().map(|_| ConfinedFolder::lifted(folder))
            };
        };
        let [fonts, plugins, ..] = allowed;
        note(&self.fonts_folder, &self.fonts_folder_confined, &next.fonts_folder, &mut next.fonts_folder_confined, fonts);
        note(&self.plugins_folder, &self.plugins_folder_confined, &next.plugins_folder, &mut next.plugins_folder_confined, plugins);
    }

    /// The [`folder_check`] of each folder preference in `values`. An empty value (the default
    /// folder) and a folder the preference already holds are not checked. The web has no folders to
    /// check.
    fn check_folders(&self, values: &Map<String, Value>) -> std::result::Result<(), String> {
        if cfg!(target_arch = "wasm32") {
            return Ok(());
        }
        let saved = self.to_json();
        for (key, v) in values {
            let (Some(check), Some(path)) = (folder_check(key), v.as_str()) else {
                continue;
            };
            let path = path.trim();
            if path.is_empty() || saved[key.as_str()].as_str().is_some_and(|s| s.trim() == path) {
                continue;
            }
            let roots = extra_folder_roots(key);
            file_access::confine(roots.as_ref(), || check(path))?;
        }
        Ok(())
    }

    /// Values of one category (`None` = all) reset to defaults.
    pub fn reset(&mut self, category: Option<&str>) {
        let d = Prefs::default().to_json();
        let mut obj = self.to_json();
        for sp in PREF_SPECS.iter().filter(|s| category.is_none_or(|c| c.eq_ignore_ascii_case(s.category))) {
            obj[sp.key] = d[sp.key].clone();
        }
        if category.is_none() {
            for g in PREF_GROUPS {
                obj[*g] = d[*g].clone();
            }
        }
        if let Ok(p) = serde_json::from_value(obj) {
            *self = p;
        }
    }

    /// The document grid Guides & Grid › Gridline every and Subdivisions set.
    pub fn grid(&self) -> GridPrefs {
        GridPrefs { spacing: self.gridline_every, subdivisions: self.grid_subdivisions }
    }
}

impl Session {
    /// Refresh the session's copy of the process-wide stroke trimming setting.
    fn refresh_stroke_trimming(&mut self) {
        self.prefs.trim_inner_stroke_lobes = vectorcraft_render::effects::stroke::trims_inner_lobes_globally();
    }

    /// Take the categories `prefs.reset` reset since the last call, each once, with `None` for a
    /// reset of every category. A frontend resets the settings it keeps itself in them.
    pub fn take_prefs_resets(&mut self) -> Vec<Option<&'static str>> {
        std::mem::take(&mut self.prefs_resets)
    }

    /// Give every open document the grid of the preferences, also one that opened with a grid of its own.
    fn apply_grid_to_documents(&mut self) {
        let grid = self.prefs.grid();
        for st in &mut self.docs {
            if st.doc.grid != grid {
                std::sync::Arc::make_mut(&mut st.doc).grid = grid.clone();
                st.revision += 1;
            }
        }
    }

    /// Replace the preferences and push the ones with engine-side consumers into open documents
    /// and the renderer (grid, history depth, render threads). The pure black that previews show is
    /// published only when `p` has another choice than the session: a caller that changes another
    /// preference leaves the choice that another session made.
    pub fn apply_prefs(&mut self, p: Prefs) {
        self.apply_named_prefs(p, &|key| key == "trimInnerStrokeLobes");
    }

    /// Apply preferences. `named` says which ones the request names, by their keys. The stroke trimming
    /// and the pure black that previews show are the whole process's: a named one is published also when
    /// this session has the value already, because another session can have set another one since.
    fn apply_named_prefs(&mut self, mut p: Prefs, named: &dyn Fn(&str) -> bool) {
        // However they are set (a dialog driven by automation too), the folders stay inside the
        // automation roots in force: a refused one keeps its value.
        let (refused, allowed) = self.prefs.keep_folders(&mut p);
        for e in refused {
            log::warn!("{e}");
        }
        self.prefs.note_confined_folders(&mut p, &allowed);
        self.install_prefs(p, named);
    }

    /// [`Self::apply_named_prefs`] with folders that were checked before.
    fn install_prefs(&mut self, mut p: Prefs, named: &dyn Fn(&str) -> bool) {
        // Tool settings and defaults saved by an earlier version are updated once.
        p.migrate_tool_settings();
        p.migrate_defaults();
        // Saved gradient presets get names no built-in preset or other saved one has.
        for (old, new) in super::gradpresets::rename_clashing_presets(&mut p.gradient_presets) {
            log::warn!("saved gradient preset {old} is listed as {new}: another preset has its name");
        }
        // The edit the active tool computes on another thread is applied first (the Preferences
        // dialog applies its settings here, outside a command). A failure to apply it was the
        // edit's own, and the preferences apply all the same.
        if self.depth == 0 {
            let _ = self.finish_tool_edit_later();
        }
        let grid_changed = p.gridline_every != self.prefs.gridline_every || p.grid_subdivisions != self.prefs.grid_subdivisions;
        let history_changed = p.history_states != self.prefs.history_states;
        let tile_edge_changed = p.pattern_tile_edge_color != self.prefs.pattern_tile_edge_color;
        if p.plugins_folder.trim().is_empty() && !self.prefs.plugins_folder.trim().is_empty() {
            super::plugin::forget_prefs_folder(self);
        }
        let lock_guides_changed = p.lock_guides_by_default != self.prefs.lock_guides_by_default;
        if named("trimInnerStrokeLobes") {
            vectorcraft_render::effects::stroke::set_trim_inner_lobes_by(p.trim_inner_stroke_lobes, self.setter);
        } else {
            p.trim_inner_stroke_lobes = vectorcraft_render::effects::stroke::trims_inner_lobes_globally();
        }
        let similar_turned_off = self.prefs.highlight_similar_objects && !p.highlight_similar_objects;
        if p.trace_presets != self.prefs.trace_presets {
            self.trace_preset_changes.replaced();
        }
        self.note_export_presets(&p);
        let dimension_defaults_changed = self.prefs.dimension_options_per_document != p.dimension_options_per_document;
        let was = std::mem::replace(&mut self.prefs, p);
        if dimension_defaults_changed {
            self.refresh_dimension_style();
        }
        // Guides & Grid › Lock Guides by Default sets the lock when it changes, the saved value at
        // start included. Otherwise the lock stays as View › Guides › Lock Guides left it.
        if lock_guides_changed {
            self.set_guides_locked(self.prefs.lock_guides_by_default);
        }
        self.follow_prefs(&was);
        self.publish_type_prefs(&was);
        self.publish_black_on_screen(&was, named("blackOnScreen"));
        vectorcraft_render::set_default_threads_by(u16::try_from(self.prefs.render_threads).ok(), self.setter);
        for st in &mut self.docs {
            if history_changed {
                st.history.limit = self.prefs.history_states as usize;
                st.trim_history();
            }
            if similar_turned_off {
                super::globaledit::forget_similar(st);
            }
            // Documents in pattern editing mode redraw their tile edge.
            if tile_edge_changed && st.doc.pattern_edit.is_some() {
                st.revision += 1;
            }
            if grid_changed {
                let d = std::sync::Arc::make_mut(&mut st.doc);
                d.grid = self.prefs.grid();
                st.revision += 1;
            }
        }
        // Plug-ins in a newly set Additional Plug-ins Folder are installed.
        super::plugin::sync_prefs(self);
    }

    /// Hand the preferences that replaced `was` to what this session keeps its own copy of them in:
    /// the outline a drag previews and the Rounded Rectangle tool.
    fn follow_prefs(&mut self, was: &Prefs) {
        // A shape a drag previews with Real-time Drawing off can depend on preferences its params
        // leave out (`shape.arc`'s `easeEnds`), so the outline measured under the old ones is
        // measured again.
        self.clear_deferred_overlay_cache();
        if self.prefs.corner_radius != was.corner_radius {
            // General › Corner Radius is the Rounded Rectangle tool's radius (#394): a tool already
            // made (active, or lent a selection tool for a drag) takes the new value.
            let r = serde_json::Value::from(self.prefs.corner_radius);
            for t in std::iter::once(&mut self.tool).chain(self.lender.as_mut()) {
                if t.id() == "roundedRectangle" {
                    t.set_option("cornerRadius", &r);
                }
            }
            // A press of the tool that is dropped keeps the new radius, also when the tool lent a
            // selection tool for the press.
            if self.press_taken_by("roundedRectangle")
                && let Some((_, saved)) = self.press_options.as_mut()
            {
                saved.insert("cornerRadius".into(), r);
            }
        }
    }

    /// Hand the fonts folder and the hyphenation exceptions that replaced those of `was` to the font
    /// catalog and the layout, which the whole process shares.
    fn publish_type_prefs(&mut self, was: &Prefs) {
        // The record of who chose the folder can change alone: who set it last decides whether its links are followed.
        if self.prefs.fonts_folder != was.fonts_folder || self.prefs.fonts_folder_confined != was.fonts_folder_confined {
            let folder = self.prefs.fonts_folder.trim();
            // A folder an automation caller chose is read without following its links out of it, in
            // later sessions too. It isn't read at all when it is now a link to another folder, or
            // when where it was is not known.
            let confined = self.prefs.fonts_folder_confined.as_ref().and_then(ConfinedFolder::roots);
            let moved = confined.as_ref().and_then(|c| c.check(folder, crate::file_access::Access::Read).err());
            if let Some(e) = &moved {
                log::warn!("the Additional Fonts Folder is not read: {e}");
            }
            let dirs = if folder.is_empty() || moved.is_some() { vec![] } else { vec![folder.into()] };
            vectorcraft_text::set_user_font_dirs_confined(dirs, confined.is_some(), Some(self.setter));
            self.fonts_folder_changed();
        }
        if self.prefs.hyphenation_exceptions != was.hyphenation_exceptions {
            // Preferences › Hyphenation › Exceptions (#394): the layout reads the process-wide list.
            vectorcraft_text::set_hyphenation_exceptions_by(&self.prefs.hyphenation_exceptions, self.setter);
            self.hyphenation_changed();
        }
    }

    /// Hand Appearance of Black › On Screen to the previews of art
    /// ([`vectorcraft_render::RenderOptions::for_preview`]), which the whole process shares, when the
    /// request names it (`named`) or it is another choice than that of `was`.
    fn publish_black_on_screen(&self, was: &Prefs, named: bool) {
        let rich = |prefs: &Prefs| prefs.black_on_screen == "rich";
        if named || rich(&self.prefs) != rich(was) {
            vectorcraft_render::set_rich_black_on_screen_by(rich(&self.prefs), self.setter);
        }
    }

    /// Once the fonts were scanned, scan again now: the fonts of the folder set last appear (or go) in
    /// the font menus, and type in them lays out again. The first scan reads it anyway. The web has no
    /// font folders.
    fn fonts_folder_changed(&mut self) {
        // Not only when the installed fonts changed: the same folder can be confined now, or no longer be, and then
        // other fonts of it are listed.
        if cfg!(not(target_arch = "wasm32")) && vectorcraft_text::FontDb::global().installed_fonts_ready() {
            // Its result only counts the faces cataloged.
            let _ = super::fonts::rescan(self, &serde_json::Value::Null);
        }
    }

    /// The hyphenation exceptions changed, and with them every text object's line breaks: type is measured
    /// again, and Repeaters fill the letters where they are now, as after a change of the fonts
    /// ([`super::fonts::fonts_changed`]).
    fn hyphenation_changed(&mut self) {
        super::fonts::fonts_changed();
        for st in &mut self.docs {
            st.revision += 1;
        }
    }
}

/// A time that a session can take what it sets from then on back to, of the settings the whole process shares: the
/// stroke trimming, the render thread count, the fonts folder, the hyphenation exceptions and the pure black that
/// previews show. Another session can have changed them since this one read its own copies.
struct SavedShared {
    stroke_trimming: SavedSetting,
    render_threads: SavedSetting,
    fonts_folder: vectorcraft_text::SavedFontDirs,
    hyphenation_exceptions: SavedSetting,
    black_on_screen: SavedSetting,
}

impl SavedShared {
    fn now(s: &Session) -> Self {
        Self {
            stroke_trimming: vectorcraft_render::effects::stroke::save_trim_inner_lobes(s.setter),
            render_threads: vectorcraft_render::save_default_threads(s.setter),
            fonts_folder: vectorcraft_text::save_user_font_dirs(s.setter),
            hyphenation_exceptions: vectorcraft_text::save_hyphenation_exceptions(s.setter),
            black_on_screen: vectorcraft_render::save_rich_black_on_screen(s.setter),
        }
    }

    /// Takes back what `s`, whose settings these are, set since, and nothing that another session set. What is in force
    /// then stays the setting of the session that made it, which can take it back itself.
    fn take_back(&self, s: &mut Session) {
        vectorcraft_render::effects::stroke::take_back_trim_inner_lobes(&self.stroke_trimming);
        vectorcraft_render::take_back_default_threads(&self.render_threads);
        vectorcraft_render::take_back_rich_black_on_screen(&self.black_on_screen);
        if vectorcraft_text::take_back_user_font_dirs(&self.fonts_folder) {
            s.fonts_folder_changed();
        }
        if vectorcraft_text::take_back_hyphenation_exceptions(&self.hyphenation_exceptions) {
            s.hyphenation_changed();
        }
    }
}

/// The id of the tool a press began with, and the options it had then.
type PressOptions = (String, Map<String, Value>);

/// The preferences before commands that may be taken back, with what the session notes about
/// changes of them. [`SavedPrefs::restore`] puts them back.
pub(crate) struct SavedPrefs {
    prefs: Prefs,
    pdf_presets: crate::store::SavedPdfPresets,
    /// The options the tools have and did not store in the preferences yet
    /// ([`Session::unstored_tool_options`]): commands that choose another tool or document store them.
    tool_options: Vec<(&'static str, Map<String, Value>)>,
    /// The options a dropped press puts back, and whether it stores them ([`Session::drop_tool_press`]).
    press_options: (Option<PressOptions>, bool),
    /// The resets a frontend had not taken yet ([`Session::take_prefs_resets`]).
    resets: Vec<Option<&'static str>>,
    /// The deletions a frontend had not taken yet ([`Session::take_deleted_export_presets`]).
    deleted_export_presets: std::collections::BTreeSet<String>,
    /// View › Guides › Lock Guides, which Lock Guides by Default sets when it changes.
    guides_locked: bool,
    /// How many times `view.guides.lock` had set it.
    guide_locks_by_view: u64,
    shared: SavedShared,
    /// The plug-in folder last loaded.
    plugin_folder: super::plugin::SavedFolder,
    trace_presets_revision: u64,
}

impl SavedPrefs {
    pub(crate) fn of(s: &Session) -> Self {
        Self {
            prefs: s.prefs.clone(),
            pdf_presets: crate::store::SavedPdfPresets::save(s.setter),
            tool_options: s.unstored_tool_options(),
            press_options: (s.press_options.clone(), s.press_options_stored),
            resets: s.prefs_resets.clone(),
            deleted_export_presets: s.deleted_export_presets.clone(),
            guides_locked: s.menu.guides_locked,
            guide_locks_by_view: s.menu.guides_locked_by_view.0,
            shared: SavedShared::now(s),
            plugin_folder: super::plugin::SavedFolder::now(s),
            trace_presets_revision: s.trace_presets_revision(),
        }
    }

    /// Put the preferences back, and in what reads its own copy of them: the process-wide settings,
    /// the font catalog and the PDF preset store. They were in force before, so the automation roots
    /// in force now are not asked about their folders. The documents keep their grid and their undo
    /// steps, which the caller puts back. Plug-ins that a folder set meanwhile installed stay.
    ///
    /// Ones still loading are not installed.
    ///
    /// Returns the preferences this replaced, for [`Session::put_back_tool_settings`] once the documents
    /// are back.
    pub(crate) fn restore(self, s: &mut Session) -> ReplacedPrefs {
        s.prefs_resets = self.resets;
        s.deleted_export_presets = self.deleted_export_presets;
        s.trace_preset_changes.forget_since(self.trace_presets_revision);
        // Each change of Lock Guides by Default set the lock, also when a later one changed it back. The last lock that
        // `view.guides.lock` set meanwhile stays.
        let (by_view, locked) = s.menu.guides_locked_by_view;
        s.menu.guides_locked = if by_view == self.guide_locks_by_view { self.guides_locked } else { locked };
        // A press that is still under way is dropped to the options it began with. One that ended meanwhile has none.
        if s.press_options.is_some() {
            (s.press_options, s.press_options_stored) = self.press_options;
        }
        // Also when the preferences are equal: the commands can have changed one and changed it back, which leaves the
        // tools without the options they had not stored.
        s.note_export_presets(&self.prefs);
        let was = std::mem::replace(&mut s.prefs, self.prefs);
        if s.prefs.trace_presets != was.trace_presets {
            s.trace_preset_changes.replaced();
        }
        self.pdf_presets.restore();
        s.follow_prefs(&was);
        self.shared.take_back(s);
        self.plugin_folder.put_back(s);
        ReplacedPrefs { prefs: was, tool_options: self.tool_options }
    }
}

/// What [`SavedPrefs::restore`] replaced, for [`Session::put_back_tool_settings`].
pub(crate) struct ReplacedPrefs {
    pub(crate) prefs: Prefs,
    /// [`Session::unstored_tool_options`] before the commands.
    pub(crate) tool_options: Vec<(&'static str, Map<String, Value>)>,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "prefs.get", "Get Preferences", [], None, "{key?} → the value of one preference (or preference group: eyedropper), or {prefs: {…all…}}; under automation read roots a folder preference outside them is null, and an export preset's folder outside them is left out", always, get),
        cmd!(
            query "prefs.set",
            "Set Preference",
            [],
            None,
            "{key, value} or {values: {key: value, …}, documentUnits?: bool=true} set preferences (validated; see prefs.list; lengths in pt or strings with a unit; unitsGeneral also sets the active document's units, one undo step, unless documentUnits is false; gridlineEvery or gridSubdivisions, also when given the value it has, gives every open document the grid of both, without an undo step; the eyedropper group takes a partial object, as eyedropper.setOptions, and a group given anything but an object is an error; a new recoveryFolder must be a folder that can be listed and written in, and a new pluginsFolder a folder that can be listed: otherwise an error, and nothing changes; an empty value is not checked) → {key: stored value, …, warnings?: [string]}; warnings is present when regularWidthTabTitles is set on a build without the condensed tab-title font, where the preference is stored but cannot change tab titles, when pluginZipArchives is set on the web build, where the preference is stored but .zip archives are not read, or when invertTextSelection is turned on without a window that can invert the colors under selected text; it also names each preference set that is stored but no longer read, because a gesture replaces it",
            always,
            set
        ),
        cmd!(query "prefs.reset", "Reset Preferences", [], None, "{category?: string} reset one category (or everything, with category left out) to defaults; an unknown category or one that is not a string is an error", always, reset),
        cmd!(query "prefs.list", "List Preferences", [], None, "{} → [{key, category, section, label, kind, value, control?, …}] every preference; control names, in English, the control or gesture that replaced the preference's row in the Preferences window; under automation read roots a folder preference's value outside them is null; on a build without the condensed tab-title font, the regularWidthTabTitles row also has warnings: [string]; on the web build the pluginZipArchives row has warnings because the web build does not read .zip archives; the invertTextSelection row has warnings while it is on without a window that can invert colors", always, list),
        cmd!(
            query "prefs.export",
            "Export Preferences",
            [],
            None,
            "{path?} write the preferences as a JSON file {format: \"vectorcraft-preferences\", version: 1, prefs: {key: value, …}}: every preference prefs.list lists and the eyedropper, perspectiveWidget, pathfinder, glyphSnap and pixelSnap groups, without the folder preferences fontsFolder, pluginsFolder, scratchPrimary, scratchSecondary, recoveryFolder and templatesFolder and without saved presets; a file over 1 MB, which prefs.import would refuse, is an error and is not written → {path, count}; without path → {data: the file's text, count}",
            always,
            export
        ),
        cmd!(
            query "prefs.import",
            "Import Preferences",
            [],
            None,
            "{path? | data?: the file's text} apply the preferences of a file prefs.export wrote (at most 1 MB). Every value is checked first, as prefs.set checks it: another format, a newer version, an unknown preference, a value of the wrong type or out of range, or a folder preference (for scratchPrimary and scratchSecondary, a folder; the choices Startup and None are read) is an error, and nothing changes. A preference an earlier version had (addToolMenuBeside, cornerToolUsesLastRadius, repeatPreviewRadialMirror, showCenterlineCommand) is skipped and not counted; a file that holds nothing else is an error, as an empty one is. Preferences the file leaves out keep their values; the open document's units stay as they are; no undo step; not a command.batch step or a dialog's preview → {imported: count, warnings?: [string]}. The reply includes warnings when the file sets regularWidthTabTitles to true on a build without the condensed tab-title face, includes pluginZipArchives on the web build, which does not read .zip archives, or sets invertTextSelection to true without a window that can invert the colors under selected text.",
            always,
            import
        ),
    ]
}

/// The `format` of a preferences file (`prefs.export`, `prefs.import`).
pub const PREFS_FORMAT: &str = "vectorcraft-preferences";

/// The `version` `prefs.export` writes; `prefs.import` refuses a newer one.
pub const PREFS_VERSION: u64 = 1;

/// The largest preferences file `prefs.import` reads.
const MAX_PREFS_FILE_BYTES: usize = 1 << 20;

/// Folder preferences, which name folders on one computer: a preferences file leaves them out, and
/// under automation read roots one outside them is not shown.
pub const FOLDER_PREFS: [&str; 6] = ["fontsFolder", "pluginsFolder", "scratchPrimary", "scratchSecondary", "recoveryFolder", "templatesFolder"];

/// The records, saved with the preferences, of the folders a confined caller chose
/// ([`ConfinedFolder`]). They name folders, and no request is shown them.
pub const CONFINED_FOLDERS: [&str; 2] = ["fontsFolderConfined", "pluginsFolderConfined"];

/// Preferences that earlier versions had. Their files name these keys, and `prefs.import` skips them.
const REMOVED_PREFS: [&str; 4] = ["addToolMenuBeside", "cornerToolUsesLastRadius", "repeatPreviewRadialMirror", "showCenterlineCommand"];

/// The scratch disk choices that are not folders.
pub const SCRATCH_CHOICES: [&str; 2] = ["Startup", "None"];

/// Does `value`, set as preference `key`, name a folder: is `key` a folder preference
/// ([`FOLDER_PREFS`]) and `value`, trimmed as the app uses it, neither empty (the default folder)
/// nor a scratch disk choice ([`SCRATCH_CHOICES`])?
pub fn names_a_folder(key: &str, value: &str) -> bool {
    let path = value.trim();
    FOLDER_PREFS.contains(&key) && !path.is_empty() && !(key.starts_with("scratch") && SCRATCH_CHOICES.contains(&path))
}

/// The preferences `prefs.export` writes: every [`PREF_SPECS`] key but the [`FOLDER_PREFS`], and
/// the [`PREF_GROUPS`].
fn exported(prefs: &crate::Prefs) -> Map<String, Value> {
    let all = prefs.to_json();
    let keys = PREF_SPECS.iter().map(|s| s.key).filter(|k| !FOLDER_PREFS.contains(k)).chain(PREF_GROUPS.iter().copied());
    keys.map(|k| (k.to_string(), all[k].clone())).collect()
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    s.refresh_stroke_trimming();
    const C: &str = "prefs.export";
    let path = text_param(p, "path", C)?;
    let prefs = exported(&s.prefs);
    let count = prefs.len();
    let file = json!({ "format": PREFS_FORMAT, "version": PREFS_VERSION, "prefs": prefs });
    let text = serde_json::to_string_pretty(&file).map_err(|e| bad(C, e.to_string()))?;
    // A file `prefs.import` would refuse is not written.
    if text.len() > MAX_PREFS_FILE_BYTES {
        return Err(bad(C, "the file is larger than 1 MB"));
    }
    match path {
        Some(path) => {
            super::fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

/// The preferences in the bytes of a preferences file, unchecked and without the [`REMOVED_PREFS`]:
/// `Err` says why the file is not one this version reads.
fn read_prefs_file(bytes: &[u8]) -> std::result::Result<Map<String, Value>, String> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not a preferences file: {e}"))?;
    let Some(file) = v.as_object() else {
        return Err("not a preferences file: no JSON object".into());
    };
    match file.get("format").and_then(Value::as_str) {
        Some(PREFS_FORMAT) => {}
        Some(format) => return Err(format!("not a preferences file (format `{format}`)")),
        None => return Err("not a preferences file: no `format`".into()),
    }
    match file.get("version").and_then(Value::as_u64) {
        Some(v) if v > PREFS_VERSION => {
            return Err(format!("the file was saved by a newer version of VectorCraft (version {v})"));
        }
        Some(1..) => {}
        _ => return Err("not a preferences file: no `version`".into()),
    }
    let Some(mut prefs) = file.get("prefs").and_then(Value::as_object).cloned() else {
        return Err("not a preferences file: no `prefs`".into());
    };
    prefs.retain(|k, _| !REMOVED_PREFS.contains(&k.as_str()));
    if prefs.is_empty() {
        return Err("the file holds no preferences".into());
    }
    // A scratch disk choice or an empty scratch disk names no folder, and is read.
    let folder = |k: &str, v: &Value| FOLDER_PREFS.contains(&k) && (!k.starts_with("scratch") || v.as_str().is_some_and(|v| names_a_folder(k, v)));
    if let Some(key) = prefs.iter().find(|(k, v)| folder(k, v)).map(|(k, _)| k) {
        return Err(format!("`{key}` names a folder, which preferences files leave out"));
    }
    Ok(prefs)
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    import_for_build(s, p, vectorcraft_text::craft_fonts::has_tab_title_face(), cfg!(target_arch = "wasm32"))
}

/// Imports preferences and reports warnings for the given build.
pub(crate) fn import_for_build(s: &mut Session, p: &Value, face_embedded: bool, web_build: bool) -> Result<Value> {
    const C: &str = "prefs.import";
    let too_large = || bad(C, "the file is larger than 1 MB");
    let bytes = match (text_param(p, "path", C)?, text_param(p, "data", C)?) {
        (Some(path), None) => super::fileio::read_file_head(path, MAX_PREFS_FILE_BYTES + 1)?,
        (None, Some(text)) if text.len() > MAX_PREFS_FILE_BYTES => return Err(too_large()),
        (None, Some(text)) => text.as_bytes().to_vec(),
        _ => return Err(bad(C, "give `path` or `data`")),
    };
    if bytes.len() > MAX_PREFS_FILE_BYTES {
        return Err(too_large());
    }
    let values = read_prefs_file(&bytes).map_err(|e| bad(C, e))?;
    let mut next = s.prefs.clone();
    next.set_values(&values).map_err(|e| bad(C, e))?;
    s.apply_named_prefs(next, &|key| values.contains_key(key));
    let mut out = json!({ "imported": values.len() });
    let warnings: Vec<&str> = values
        .keys()
        .filter(|k| k.as_str() != "regularWidthTabTitles" || s.prefs.regular_width_tab_titles)
        .filter_map(|k| preference_warning(s, k, face_embedded, web_build))
        .collect();
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// The preferences as `prefs.get`, `prefs.list`, `prefs.set` and `prefs.reset` show them to the
/// request being served. Under automation read roots, a folder preference ([`FOLDER_PREFS`]) outside
/// them is `null`, as `ui.inspect` leaves it out, the `folder` of an export preset or of the last
/// Export for Screens outside them is left out ([`leave_out_hidden_export_folders`]), and a page background image outside them in Save for Web's settings and presets is
/// empty ([`super::webexport::leave_out_hidden_backgrounds`]), as one a script's command may not read is. An empty value (the default folder) and a scratch
/// disk choice ([`SCRATCH_CHOICES`]) are shown. Without roots the preferences are shown as they are,
/// without the records of who chose a folder ([`CONFINED_FOLDERS`]).
fn shown_prefs(prefs: &Prefs) -> Value {
    let mut all = prefs.to_json();
    if let Some(all) = all.as_object_mut() {
        all.retain(|key, _| !CONFINED_FOLDERS.contains(&key.as_str()));
        // Also for a script's command, which `webExport.settings` answers by the same rule.
        super::webexport::leave_out_hidden_backgrounds(all);
    }
    if crate::file_access::current().is_none() {
        return all;
    }
    for key in FOLDER_PREFS {
        let Some(path) = all[key].as_str() else {
            continue;
        };
        if hidden_folder(path) && !(key.starts_with("scratch") && SCRATCH_CHOICES.contains(&path.trim())) {
            all[key] = Value::Null;
        }
    }
    if let Some(all) = all.as_object_mut() {
        leave_out_hidden_export_folders(all);
    }
    all
}

/// Whether `path`, trimmed as the app trims a folder before it uses it, is a folder the request being
/// served may not read. Under read roots another platform's absolute path
/// ([`crate::file_access::written_elsewhere`]) is one: the check reads it as a name in the working folder.
fn hidden_folder(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty() && (crate::file_access::written_elsewhere(path) || crate::file_access::check_read(path).is_err())
}

/// Takes out of `prefs`, the preferences as JSON, the export folders the request being served may not
/// read: the ones of the export presets and of the last Export for Screens.
pub fn leave_out_hidden_export_folders(prefs: &mut serde_json::Map<String, Value>) {
    let leave_out = |settings: &mut Value| {
        if let Some(settings) = settings.as_object_mut()
            && settings.get("folder").and_then(Value::as_str).is_some_and(hidden_folder)
        {
            settings.remove("folder");
        }
    };
    if let Some(last) = prefs.get_mut("lastScreenExport") {
        leave_out(last);
    }
    let presets = prefs.get_mut("screenExportPresets").and_then(Value::as_array_mut);
    presets.into_iter().flatten().filter_map(|preset| preset.get_mut("settings")).for_each(leave_out);
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    s.refresh_stroke_trimming();
    let all = shown_prefs(&s.prefs);
    match super::recorded_text(p, "key", "prefs.get")? {
        Some(k) if spec(k).is_some() || PREF_GROUPS.contains(&k) => Ok(all[k].clone()),
        Some(k) => Err(bad("prefs.get", format!("unknown preference `{k}`"))),
        None => Ok(json!({ "prefs": all })),
    }
}

/// Explains why a stored preference has no effect in this build or, for Invert Colors Under Selected Text while it is on,
/// in this session's window.
fn preference_warning(s: &Session, key: &str, face_embedded: bool, web_build: bool) -> Option<&'static str> {
    match key {
        "invertTextSelection" if s.prefs.invert_text_selection && !s.can_invert_text_selection => {
            Some("invertTextSelection is stored but selected text keeps the tint: this session has no window that can invert the colors under it.")
        }
        "regularWidthTabTitles" if !face_embedded => {
            Some("regularWidthTabTitles is stored but does not change tab titles: this build does not embed the condensed tab-title font.")
        }
        "pluginZipArchives" if web_build => Some("pluginZipArchives is stored but has no effect: the web build does not read .zip archives."),
        _ => None,
    }
}

/// Says that a preference replaced by a gesture that always works ([`PrefControl::Always`]) is stored but has no effect.
pub(crate) fn unread_warning(sp: &PrefSpec) -> Option<String> {
    match sp.control {
        PrefControl::Always(gesture) => Some(format!("{} is stored but has no effect: {gesture} always works.", sp.key)),
        PrefControl::Row | PrefControl::At(_) => None,
    }
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    set_for_build(s, p, vectorcraft_text::craft_fonts::has_tab_title_face(), cfg!(target_arch = "wasm32"))
}

/// Sets preferences and reports warnings for the given build.
pub(crate) fn set_for_build(s: &mut Session, p: &Value, face_embedded: bool, web_build: bool) -> Result<Value> {
    let mut values = match p.get("values") {
        None => serde_json::Map::new(),
        Some(Value::Object(values)) => values.clone(),
        Some(_) if super::is_reading_saved_step() => serde_json::Map::new(),
        Some(_) => return Err(bad("prefs.set", "`values` must be an object")),
    };
    if let Some(k) = super::recorded_text(p, "key", "prefs.set")? {
        values.insert(k.to_string(), p.get("value").cloned().ok_or_else(|| bad("prefs.set", "missing `value`"))?);
    }
    if values.is_empty() {
        return Err(bad("prefs.set", "give {key, value} or {values}"));
    }
    let document_units = switch_or(p, "documentUnits", true, "prefs.set")?;
    let mut next = s.prefs.clone();
    next.set_values(&values).map_err(|e| bad("prefs.set", e))?;
    let (refused, allowed) = s.prefs.keep_folders_with(&mut next, |key| extra_folder_roots(key).or_else(file_access::current));
    if let Some(e) = refused.into_iter().next() {
        return Err(EngineError::Other(e));
    }
    s.prefs.check_folders(&values).map_err(EngineError::Other)?;
    s.prefs.note_confined_folders(&mut next, &allowed);
    s.install_prefs(next, &|key| values.contains_key(key));
    // A grid set to the size the preferences already have still replaces the one a document was saved with.
    if values.contains_key("gridlineEvery") || values.contains_key("gridSubdivisions") {
        s.apply_grid_to_documents();
    }
    // Units ▸ General is also the open document's units (as Document Setup sets them).
    if document_units && values.contains_key("unitsGeneral") && s.active().is_some() {
        s.set_document_units(s.default_units())?;
    }
    let all = shown_prefs(&s.prefs);
    let mut out: serde_json::Map<String, Value> = values.keys().map(|k| (k.clone(), all[k.as_str()].clone())).collect();
    // A preference that cannot take effect in this build or window is still stored; the reply says so beside the values.
    let mut warnings: Vec<String> = values.keys().filter_map(|k| preference_warning(s, k, face_embedded, web_build)).map(str::to_string).collect();
    // `prefs.import` gives no such warning: every exported file holds every preference.
    warnings.extend(values.keys().filter_map(|k| spec(k)).filter_map(unread_warning));
    if !warnings.is_empty() {
        out.insert("warnings".into(), json!(warnings));
    }
    Ok(Value::Object(out))
}

fn reset(s: &mut Session, p: &Value) -> Result<Value> {
    let cat = text_param(p, "category", "prefs.reset")?;
    let known = |c: &str| {
        PREF_CATEGORIES.iter().copied().find(|x| x.eq_ignore_ascii_case(c)).ok_or_else(|| bad("prefs.reset", format!("unknown category `{c}`")))
    };
    let category = cat.map(known).transpose()?;
    let mut next = s.prefs.clone();
    next.reset(category);
    s.apply_named_prefs(next, &|key| category.is_none_or(|c| spec(key).is_some_and(|sp| sp.category == c)));
    if !s.prefs_resets.contains(&category) {
        s.prefs_resets.push(category);
    }
    Ok(json!({ "prefs": shown_prefs(&s.prefs) }))
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    list_for_build(s, p, vectorcraft_text::craft_fonts::has_tab_title_face(), cfg!(target_arch = "wasm32"))
}

/// What `prefs.list` says of the preference `sp`, whose value is `value`, without warnings.
pub(crate) fn list_row(sp: &PrefSpec, value: &Value) -> Value {
    let mut o = json!({"key": sp.key, "category": sp.category, "section": sp.section, "label": sp.label, "value": value});
    match sp.kind {
        PrefKind::Bool => o["kind"] = json!("bool"),
        PrefKind::Num { min, max, unit } => {
            o["kind"] = json!("number");
            o["min"] = json!(min);
            o["max"] = json!(max);
            o["unit"] = json!(unit);
        }
        PrefKind::Length { min, max, measure } => {
            o["kind"] = json!("number");
            o["min"] = json!(min);
            o["max"] = json!(max);
            o["unit"] = json!("pt");
            o["measure"] = json!(measure.name());
        }
        PrefKind::Int { min, max } => {
            o["kind"] = json!("integer");
            o["min"] = json!(min);
            o["max"] = json!(max);
        }
        PrefKind::Choice(c) => {
            o["kind"] = json!("choice");
            o["options"] = json!(c.iter().map(|x| x.0).collect::<Vec<_>>());
        }
        PrefKind::Color => o["kind"] = json!("color"),
        PrefKind::Text => o["kind"] = json!("text"),
    }
    if let Some(place) = sp.control.place() {
        o["control"] = json!(place);
    }
    o
}

/// Lists preferences with warnings for the given build.
pub(crate) fn list_for_build(s: &mut Session, _: &Value, face_embedded: bool, web_build: bool) -> Result<Value> {
    s.refresh_stroke_trimming();
    let all = shown_prefs(&s.prefs);
    Ok(Value::Array(
        PREF_SPECS
            .iter()
            .map(|sp| {
                let mut o = list_row(sp, &all[sp.key]);
                if let Some(warning) = preference_warning(s, sp.key, face_embedded, web_build) {
                    o["warnings"] = json!([warning]);
                }
                o
            })
            .collect(),
    ))
}
