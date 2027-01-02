//! Shape Builder Tool Options (double-click the Shape Builder tool): the options the tool keeps,
//! which last across tool switches and are saved with the preferences. OK sets them with
//! `tool.setOption {tool: "shapeBuilder", values}`.
//!
//! Fields: `gapDetection` and `gapLength` (Gap Detection), `openFilledAsClosed` (Consider Open
//! Filled Paths as Closed), `clickStrokeSplitsPath` (In Merge Mode, Clicking Stroke Splits the
//! Path), `pickColorFrom` (`artwork` or `swatches`), `cursorSwatchPreview` (with `swatches`),
//! `selection` (`freeform` or `straightLine`), `highlightFill` (Highlight: Fill),
//! `highlightStroke` (Highlight: Stroke When Editable), `highlightColor` (its color: `#rrggbb`,
//! or a layer color's name such as "Red") and `liveBlendsAsSteps` (Include Live Blends).

use craft::ui::contract::ShowContainer as _;
use craft::ui::layout_components::Row;
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};
use vectorcraft_tools::builder::{GAP_LENGTHS, SHAPE_BUILDER_MAX_GAP};

use super::option_form::{self, OptionSpec, Rows, is_on, pick};
use crate::VectorcraftApp;

/// The dialog kind of Shape Builder Tool Options.
pub const KIND: &str = "shapeBuilderOptions";

/// The tool whose options the dialog sets. The Fill Area tool shares them (`vectorcraft_tools::settings`), so its
/// Gap Detection and open-filled-path options take them too.
// PLAN: the sheet has `run` take the tool from `extra` ("fillArea"); the engine already gives Fill Area the Shape
// Builder's options, so the dialog always sets "shapeBuilder".
const TOOL: &str = "shapeBuilder";

/// The options the dialog edits.
const KEYS: [&str; 11] = [
    "openFilledAsClosed",
    "pickColorFrom",
    "cursorSwatchPreview",
    "selection",
    "highlightFill",
    "gapDetection",
    "gapLength",
    "clickStrokeSplitsPath",
    "highlightStroke",
    "highlightColor",
    "liveBlendsAsSteps",
];

/// The gap length picking Custom starts from, in points.
const CUSTOM_GAP: f64 = 9.0;

/// The dialog's description for the option form.
pub(crate) static SPEC: OptionSpec = OptionSpec {
    key: KIND,
    title: || option_form::tool_title(TOOL),
    tool: Some(TOOL),
    keys: &KEYS,
    colors: &["highlightColor"],
    preview: false,
    body,
    inactive: |values, key| match key {
        "gapLength" => !is_on(values, "gapDetection"),
        "highlightColor" => !is_on(values, "highlightStroke"),
        // Cursor Swatch Preview can be changed with Color Swatches only.
        "cursorSwatchPreview" => values.get("pickColorFrom").and_then(Value::as_str) != Some("swatches"),
        _ => false,
    },
    run: |app, values, _| option_form::set_tool_options(app, TOOL, values),
    cancelled: None,
};

/// The Fill Area tool's rows in the Properties panel: the options it takes from the Shape Builder.
pub(crate) static FILL_AREA: OptionSpec = OptionSpec {
    key: KIND,
    title: || option_form::tool_title("fillArea"),
    tool: Some("fillArea"),
    keys: &["gapDetection", "gapLength", "openFilledAsClosed"],
    colors: &[],
    preview: false,
    body: gap_rows,
    inactive: |values, key| key == "gapLength" && !is_on(values, "gapDetection"),
    run: |app, values, _| option_form::set_tool_options(app, "fillArea", values),
    cancelled: None,
};

/// Open the Shape Builder's options with their current values.
pub fn open(app: &mut VectorcraftApp) -> Value {
    option_form::open_tool(app, &SPEC, TOOL).unwrap_or_else(|e| json!({ "error": e }))
}

/// The rows of the options the Shape Builder shares with the Fill Area tool.
fn gap_rows(ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    rows.check(ui, "gapDetection", tl!("Gap Detection"), true);
    let detection = rows.flag("gapDetection");
    let length = rows.float("gapLength", GAP_LENGTHS[0]);
    // The preset the length is, else Custom, the entry after the presets.
    let shown = GAP_LENGTHS.iter().position(|n| *n == length).unwrap_or(GAP_LENGTHS.len());
    rows.field(ui, tl!("Gap Length"), detection, |ui, rows, label| {
        Row::new().show(ui, |ui, _| {
            if let Some(at) = pick(ui, label, shown, &[tl!("Small"), tl!("Medium"), tl!("Large"), tl!("Custom")]) {
                rows.set("gapLength", json!(GAP_LENGTHS.get(at).copied().unwrap_or(CUSTOM_GAP)));
            }
            rows.number(ui, "gapLength", tl!("Custom"), 0.0..=SHAPE_BUILDER_MAX_GAP, UnitKind::Points, shown == GAP_LENGTHS.len());
        });
    });
    rows.check(ui, "openFilledAsClosed", tl!("Consider Open Filled Paths as Closed"), true);
}

fn body(ui: &mut egui::Ui, rows: &mut Rows<'_>) {
    gap_rows(ui, rows);
    rows.check(ui, "clickStrokeSplitsPath", tl!("In Merge Mode, Clicking Stroke Splits the Path"), true);
    rows.check(ui, "liveBlendsAsSteps", tl!("Include Live Blends"), false);
    rows.field(ui, tl!("Pick Color From"), true, |ui, rows, label| {
        rows.select(ui, "pickColorFrom", label, &[("artwork", tl!("Artwork")), ("swatches", tl!("Color Swatches"))]);
    });
    let swatches = rows.text("pickColorFrom") == "swatches";
    rows.check(ui, "cursorSwatchPreview", tl!("Cursor Swatch Preview"), swatches);
    rows.field(ui, tl!("Selection"), true, |ui, rows, label| {
        rows.radios(ui, "selection", label, &[("freeform", tl!("Freeform")), ("straightLine", tl!("Straight Line"))]);
    });
    rows.field(ui, tl!("Highlight"), true, |ui, rows, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            rows.check(ui, "highlightFill", tl!("Fill"), true);
            rows.check(ui, "highlightStroke", tl!("Stroke When Editable"), true);
        });
    });
    // The stroke highlight takes a layer color, or any other color from Select Custom Color….
    let stroke = rows.flag("highlightStroke");
    rows.field(ui, tl!("Color"), stroke, |ui, rows, label| rows.color(ui, "highlightColor", label, stroke));
}
