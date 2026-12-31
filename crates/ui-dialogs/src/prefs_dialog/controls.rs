//! How the Preferences window draws some of its rows: the decimals and step of each number row, the unit an integer
//! row counts, the choices drawn as segments, the swatches of the accent colors, the labels that name a modifier key
//! as the platform does, the Title Bar choice over its two preferences, and the Automatic Render Threads box over
//! Render Threads.

use craft::theme::Rgba;
use craft::ui::runtime::env::UnitKind;

use crate::theme::Accent;

/// The decimals each number row shows, and the step its arrow keys and the wheel take (`None`: the row's own).
const NUMBERS: &[(&str, u8, Option<f64>)] = &[
    ("constrainAngle", 1, None),
    ("keyHoldDelay", 2, Some(0.05)),
    ("selectionTolerance", 1, None),
    ("snapToPointTolerance", 1, None),
    ("hideCornerWidgetAbove", 0, None),
    ("trackingIncrement", 0, None),
    ("rotationTickStep", 3, None),
    ("rotationShiftStep", 3, None),
    ("snappingTolerance", 1, None),
];

/// The decimals of a number row [`NUMBERS`] does not list.
const DECIMALS: u8 = 3;

/// The decimals the number row `key` shows and its step.
pub fn number(key: &str) -> (u8, Option<f64>) {
    NUMBERS.iter().find(|n| n.0 == key).map_or((DECIMALS, None), |n| (n.1, n.2))
}

/// What the integer row `key` counts, shown after its field.
pub fn int_unit(key: &str) -> Option<UnitKind> {
    match key {
        "autosaveInterval" | "saveToFileInterval" => Some(UnitKind::Minutes),
        _ => None,
    }
}

/// The choices drawn as segments while their labels fit ([`SEGMENT_WIDTH`]).
const SEGMENTED: &[&str] = &[
    "uiColorScheme",
    "uiToolIcons",
    "toolIconSize",
    "fontPreviewSize",
    "guideStyle",
    "gridStyle",
    "transparencyGridSize",
    "pdfTextAs",
    "pluginInstructionBudget",
];

/// The most character widths the labels of a segmented choice take together, a wide (East Asian) character counting
/// as two: they then fit beside each other in the window at its least width. A longer choice is a drop-down.
const SEGMENT_WIDTH: usize = 24;

/// Whether the choice `key`, whose options read `labels` in the interface's language, is drawn as segments.
pub fn segmented<'l>(key: &str, labels: impl IntoIterator<Item = &'l str>) -> bool {
    SEGMENTED.contains(&key) && labels.into_iter().map(width).sum::<usize>() <= SEGMENT_WIDTH
}

/// The width of `text` in characters, a wide character counting as two.
fn width(text: &str) -> usize {
    text.chars().map(|c| if wide(c) { 2 } else { 1 }).sum()
}

/// Whether `c` is drawn about twice as wide as a Latin letter: Hangul, CJK ideographs, kana and full-width forms.
fn wide(c: char) -> bool {
    matches!(u32::from(c), 0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xff60 | 0xffe0..=0xffe6)
}

/// User Interface › Accent Color: each accent's color, as panels at the `dark` or light brightness draw it.
pub fn accent_colors(dark: bool) -> Vec<(&'static str, Rgba)> {
    Accent::ALL
        .iter()
        .map(|a| {
            let [_, r, g, b] = a.seed_hex(dark).to_be_bytes();
            (a.id(), Rgba::rgb(r, g, b))
        })
        .collect()
}

/// The label of the row `key` where it names a modifier key, Command or Option on a Mac (`mac`) and Ctrl or Alt
/// elsewhere; `None` for the other rows.
pub fn modifier_label(key: &str, mac: bool) -> Option<&'static str> {
    modifier_name(key, mac).map(crate::i18n::t)
}

/// [`modifier_label`] in English.
pub fn modifier_name(key: &str, mac: bool) -> Option<&'static str> {
    Some(match (key, mac) {
        ("ctrlClickSelectsBehind", true) => tl_later!("Command-Click to Select Objects Behind"),
        ("ctrlClickSelectsBehind", false) => tl_later!("Ctrl-Click to Select Objects Behind"),
        ("keepDrawingToolDuringSelectionHold", true) => tl_later!("Switch Selection Tools Keeps the Drawing Tool During a Command Hold"),
        ("keepDrawingToolDuringSelectionHold", false) => tl_later!("Switch Selection Tools Keeps the Drawing Tool During a Ctrl Hold"),
        ("ctrlWheelScrollsSideways", true) => tl_later!("Scroll Sideways with Command + Wheel"),
        ("ctrlWheelScrollsSideways", false) => tl_later!("Scroll Sideways with Ctrl + Wheel"),
        ("cmdDragScalesHandles", true) => tl_later!("Command-Drag Scales Both Handles in Proportion"),
        ("cmdDragScalesHandles", false) => tl_later!("Ctrl-Drag Scales Both Handles in Proportion"),
        ("altDragKeepsCopy", true) => tl_later!("Option-Drag Keeps the Copy When Option Is Released First"),
        ("altDragKeepsCopy", false) => tl_later!("Alt-Drag Keeps the Copy When Alt Is Released First"),
        ("cmdRulerDragArtboardGuides", true) => tl_later!("Artboard Guides with Command + Ruler Drag"),
        ("cmdRulerDragArtboardGuides", false) => tl_later!("Artboard Guides with Ctrl + Ruler Drag"),
        _ => return None,
    })
}

/// The row key of User Interface › Title Bar on Linux and the BSDs, one choice over the preferences `systemTitleBar` and
/// `appTitleBar` that is no preference of its own.
pub const TITLE_BAR_KEY: &str = "titleBar";

/// The English label of [`TITLE_BAR_KEY`].
pub const TITLE_BAR_LABEL: &str = "Title Bar";

/// The choices of [`TITLE_BAR_KEY`]: each one's id and its English label.
pub const TITLE_BARS: [(&str, &str); 3] = [("automatic", tl_later!("Automatic")), ("system", tl_later!("System")), ("app", tl_later!("VectorCraft"))];

/// The saved choice of [`TITLE_BARS`] represented by `systemTitleBar` and `appTitleBar`. When both are on, the saved
/// choice is System. An environment override can still choose the running window's frame.
pub fn title_bar(system: bool, app: bool) -> &'static str {
    match (system, app) {
        (true, _) => "system",
        (false, true) => "app",
        (false, false) => "automatic",
    }
}

/// The values of `systemTitleBar` and `appTitleBar` that the choice `id` of [`TITLE_BARS`] sets; `None` for another id.
pub fn title_bar_prefs(id: &str) -> Option<(bool, bool)> {
    match id {
        "automatic" => Some((false, false)),
        "system" => Some((true, false)),
        "app" => Some((false, true)),
        _ => None,
    }
}

/// The row key of Performance › Automatic Render Threads, a box over Render Threads that is no preference of its own:
/// on, Render Threads holds -1 and its field is dimmed.
pub const AUTO_THREADS_KEY: &str = "renderThreadsAutomatic";

/// The English label of [`AUTO_THREADS_KEY`].
pub const AUTO_THREADS_LABEL: &str = "Automatic Render Threads";

/// The Render Threads value of the Automatic box: the renderer's own count.
pub const AUTO_THREADS: i64 = -1;

/// The most worker threads Render Threads takes.
pub const MAX_THREADS: i64 = vectorcraft_render::MAX_THREADS as i64;

/// Reads the renderer's current automatic thread count.
pub fn automatic_threads() -> i64 {
    i64::from(vectorcraft_render::automatic_default_threads())
}

/// The number rows [`NUMBERS`] lists.
#[cfg(any(test, feature = "testing"))]
pub fn numbers() -> impl Iterator<Item = &'static str> {
    NUMBERS.iter().map(|n| n.0)
}

/// The choices [`SEGMENTED`] lists.
#[cfg(any(test, feature = "testing"))]
pub fn segmented_keys() -> impl Iterator<Item = &'static str> {
    SEGMENTED.iter().copied()
}
