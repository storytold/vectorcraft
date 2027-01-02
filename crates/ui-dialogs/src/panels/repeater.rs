//! What the dialogs and panels of this crate use of the app's `panels::repeater`.

use super::attributes::side_name;
use craft::ui::contract::{Bind, Entry, Props, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::form::Field;
use craft::ui::pickers::Select;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::MIN_FIXED_SEGMENT_GAP;

pub mod sources;

/// The Grid layout's flips: (options key, label, whether it flips alternate grid rows rather than
/// columns, whether the flip is horizontal rather than vertical along the grid's axes). Each button's
/// icon and description follow the grid's Rotation (`flip_look`).
pub const FLIPS: [(&str, &str, bool, bool); 4] = [
    ("flipRowsHorizontal", "Flip Alternate Rows Horizontally", true, true),
    ("flipRowsVertical", "Flip Alternate Rows Vertically", true, false),
    ("flipColumnsHorizontal", "Flip Alternate Columns Horizontally", false, true),
    ("flipColumnsVertical", "Flip Alternate Columns Vertically", false, false),
];

/// The Hex Grid choices: (`hexGrid` value, name).
pub fn hex_grids() -> [(&'static str, &'static str); 5] {
    [
        ("none", tl!("None")),
        ("auto", tl!("Automatic")),
        ("hexByRow", tl!("Hex by Row")),
        ("hexByColumn", tl!("Hex by Column")),
        (MATCH_SHAPE, tl!("Match Shape Angle")),
    ]
}

/// The `hexGrid` value that turns the grid to the hexagon it repeats.
pub const MATCH_SHAPE: &str = "matchShape";

/// The Grid option that makes a resize change the number of copies.
pub const RESIZE_COUNT: &str = tl_later!("Resize Changes Copy Count");

/// The label of `angle`, which turns the layout.
pub const ROTATION: &str = tl_later!("Rotation:");

/// The label of `scaleMin`, the size of the copies over white.
pub const MINIMUM_SCALE: &str = tl_later!("Minimum Scale:");

/// The label of `scaleMax`, the size of the copies over black.
pub const MAXIMUM_SCALE: &str = tl_later!("Maximum Scale:");

/// The label of `toneRotation`, the turn of the copies over black.
pub const TONE_ROTATION: &str = tl_later!("Tone Rotation:");

/// The reason [`RESIZE_COUNT`] gives while the Repeater has template areas.
pub const RESIZE_COUNT_TEMPLATE_NOTE: &str = tl_later!("Resizing a Repeater that has a template always stretches its copies.");

/// Whether the copies follow the boundary's own path: Along Path with the Default shape. In Along Path,
/// Scaled Path and Rotation are enabled for the other shapes. `path` is the Repeater's `pathOptions`.
pub fn follows_boundary_path(layout: &str, path: &Value) -> bool {
    layout == "alongPath" && path["shape"].as_str().unwrap_or("default") == "default"
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// The (options key, icon) of each flip button the panel showed.
    pub static SHOWN_FLIP_ICONS: std::cell::RefCell<Vec<(&'static str, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A labeled row: `label` (a catalog string with its colon) names the row and its control.
pub fn row(ui: &mut Ui, label: &str, body: impl FnMut(&mut Ui, &str)) {
    row_unless(ui, label, None, body);
}

/// A [`row`] whose label is dimmed while `off` gives a reason. The body dims its control with [`dimmed_for`].
pub fn row_unless(ui: &mut Ui, label: &str, off: Option<&'static str>, mut body: impl FnMut(&mut Ui, &str)) {
    let name = side_name(label);
    Field::new(name.clone()).enabled(off.is_none()).show(ui, |ui, _| body(ui, &name));
}

/// `control`, named `name`, as it is with no reason in `off`. With one, the control is dimmed and takes no edits, and
/// its tooltip and accessible description give the reason.
pub fn dimmed_for<P: Props>(control: P, name: &str, off: Option<&'static str>) -> P {
    match off {
        Some(reason) => control.enabled(false).description(reason).tooltip(TooltipSpec::new(name.to_owned()).disabled_text(reason)),
        None => control,
    }
}

/// The Layout drop-down on `layout`; the `object.repeater.options` params of a layout picked in it.
pub fn layout_option(ui: &mut Ui, layout: &str, path: &Value, has_template: bool, template: Option<u64>) -> Option<Value> {
    let layouts = [
        ("grid", tl!("Grid")),
        ("alongPath", tl!("Along Path")),
        ("offsetPath", tl!("Offset Path")),
        ("zigZag", tl!("ZigZag")),
        ("waves", tl!("Waves")),
        ("concentric", tl!("Concentric")),
        ("spiral", tl!("Spiral")),
        ("offsetSpiral", tl!("Offset Spiral")),
        ("polygonalSpiral", tl!("Polygonal Spiral")),
        ("swirlingLines", tl!("Swirling Lines")),
        ("sunflower", tl!("Sunflower")),
        ("random", tl!("Random")),
        ("dispersed", tl!("Dispersed")),
        ("halton", tl!("Halton")),
        ("hammersley", tl!("Hammersley")),
        ("scattered", tl!("Scattered")),
        ("shapes", tl!("Shapes")),
        ("template", tl!("Template")),
        ("recursion", tl!("Recursion Tiles")),
    ]
    .map(|(id, name)| Entry::new(id.to_owned(), name));
    let mut choice = None;
    row(ui, tl!("Geometry:"), |ui, name| {
        let pick = Select::new(name.to_owned(), Bind::given(layout.to_owned()), &layouts).show(ui);
        if let Some(next) = pick.events.committed() {
            // ZigZag and Waves with automatic segments read the path gap as the fixed segment
            // gap, so switching to them raises a gap below the minimum in the same edit.
            let automatic = path["fixedSegments"].as_u64().unwrap_or(0) == 0;
            let low = automatic && path["fixedSegmentGap"] == true && path["gap"].as_f64().is_none_or(|gap| gap < MIN_FIXED_SEGMENT_GAP);
            choice = Some(
                if next == "template"
                    && !has_template
                    && let Some(id) = template
                {
                    json!({ "geometry": next, "templateId": id })
                } else if low && matches!(next.as_str(), "zigZag" | "waves") {
                    json!({ "geometry": next, "pathOptions": { "gap": MIN_FIXED_SEGMENT_GAP } })
                } else {
                    json!({ "geometry": next })
                },
            );
        }
    });
    choice
}
