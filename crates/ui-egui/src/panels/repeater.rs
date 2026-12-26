//! Repeater panel (Window › Repeater): the Grid layout of the selected Repeater. Every control runs
//! `object.repeater.options`, so a change shows on the canvas at once as one undo step: Extent
//! (the cell's width and height, linked by the Constrain Width and Height Proportions link),
//! Hex Grid and its Gap (they set Space and Shift until one of those is edited), Space, Shift,
//! Content, Angle, Fixed Tile Count, Vertical First, Resize Changes Copy Count (a Repeater without this
//! option shows the `repeaterResizeChangesCount` preference), the four buttons that flip every other row or
//! column, Copy Rotation (every layout) and Clipped Content. The footer runs Make
//! (`object.repeater.make`, on the selected shapes and a path for them to fill), Release (`object.repeat.release`), Options…
//! (the Repeater Style dialog), Expand (`object.repeat.expand`) and Convert to Symbol Set
//! (`object.repeater.toSymbolSet`): icon buttons that stay on the panel whether or not a Repeater
//! is selected. All but Make act on the Repeater the panel shows. Make is dimmed when Make Repeater
//! would refuse the selection. A Repeater that would go past the canvas range is refused after the
//! click, with the reason in the status bar. The other buttons are dimmed when the panel shows no
//! Repeater. A dimmed button's tooltip gives the reason. During an interaction with something selected, the panel skips the
//! check, so Make keeps its last result for the active document or is dimmed with
//! "Finish the active edit first." if there is no result. With no Repeater selected the panel
//! shows how to make one, with the Repeater tool (`object.repeater.tool`), and Resize Changes Copy Count
//! sets the `repeaterResizeChangesCount` preference, which new Repeaters start with. The panel lists
//! the same rows for every setting of the chosen geometry, so changing an option does not move
//! them. A row that the current settings turn off is dimmed, with a tooltip that says what turns
//! it on. The panel menu saves the Repeater's geometry as a
//! style in the document or as a preset (`object.repeater.geometry.save`), applies a saved one
//! (`object.repeater.geometry.apply`), and copies and pastes it (`object.repeater.geometry.copy`
//! and `object.repeater.geometry.paste`). Its last row is Convert to Symbol Set.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Bracket, Entry, Props, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{Label, LengthUnits};
use craft::ui::text::{NumberField, link_toggle};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::{MIN_FIXED_SEGMENT_GAP, applied_turn};

use super::attributes::side_name;
use super::selection_len;
use super::transform::{nearer_quarter_turn, turned_flip_icons};
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;

pub const ID: &str = "repeater";

/// The Grid layout's flips: (options key, label, whether it flips alternate grid rows rather than
/// columns, whether the flip is horizontal rather than vertical along the grid's axes). Each button's
/// icon and description follow the grid's Angle ([`flip_look`]).
pub(crate) const FLIPS: [(&str, &str, bool, bool); 4] = [
    ("flipRowsHorizontal", "Flip Alternate Rows Horizontally", true, true),
    ("flipRowsVertical", "Flip Alternate Rows Vertically", true, false),
    ("flipColumnsHorizontal", "Flip Alternate Columns Horizontally", false, true),
    ("flipColumnsVertical", "Flip Alternate Columns Vertically", false, false),
];

/// The Hex Grid choices: (`hexGrid` value, name).
pub(crate) fn hex_grids() -> [(&'static str, &'static str); 4] {
    [("none", tl!("None")), ("auto", tl!("Automatic")), ("hexByRow", tl!("Hex by Row")), ("hexByColumn", tl!("Hex by Column"))]
}

/// The icon of a flip that mirrors every other grid row or column running across the page, left to right.
const FLIP_ROWS_LEFT_RIGHT_ICON: &str = "dc-flip-rows-left-right";

/// The icon of a flip that mirrors every other grid row or column running across the page, top to bottom.
const FLIP_ROWS_TOP_BOTTOM_ICON: &str = "dc-flip-rows-top-bottom";

/// The icon of a flip that mirrors every other grid row or column running down the page, left to right.
const FLIP_COLUMNS_LEFT_RIGHT_ICON: &str = "dc-flip-columns-left-right";

/// The icon of a flip that mirrors every other grid row or column running down the page, top to bottom.
const FLIP_COLUMNS_TOP_BOTTOM_ICON: &str = "dc-flip-columns-top-bottom";

/// The sentence that a flip button's description adds while another flip button is on.
const FLIP_COMBINE_NOTE: &str =
    tl_later!("Where two flips mirror the same copy, two mirrors the same way cancel, and a mirror each way turns it halfway around.");

/// The sentence that a flip button's description adds while Rotate by Tone turns the copies.
const FLIP_TONE_NOTE: &str = tl_later!("Rotate by Tone then turns each copy by an angle set by the darkness of the backdrop under it.");

/// The sentence that a flip button's description adds while Distorted is on.
const FLIP_DISTORTED_NOTE: &str =
    tl_later!("Distorted then applies any visible object-level geometry effects of the boundary to the copies as a group.");

/// The Grid option that makes a resize change the number of copies.
pub(crate) const RESIZE_COUNT: &str = tl_later!("Resize Changes Copy Count");

/// What [`RESIZE_COUNT`] does.
const RESIZE_COUNT_NOTE: &str = tl_later!(
    "Resizing this Repeater keeps the size of its copies and fits more or fewer of them. Fixed Tile Count fits the spacing to the new boundary. When off, resizing stretches the copies."
);

/// The reason [`RESIZE_COUNT`] gives while the Repeater has template areas.
const RESIZE_COUNT_TEMPLATE_NOTE: &str = tl_later!("Resizing a Repeater that has a template always stretches its copies.");

/// The icon and the English description of a flip of alternate grid `rows` (or columns) that is
/// `horizontal` (or vertical) along the axes of a grid turned by `angle` degrees. The icon draws
/// the grid rows or columns that the button mirrors as straight bands running across or down the
/// page, following the direction of those lines at the grid's Angle, and shows the page direction
/// of the mirror. When the grid is nearer a quarter turn than upright ([`nearer_quarter_turn`]),
/// its rows run nearer up and down the page, so the row and column icons swap. When Shift Y for a
/// row flip or Shift X for a column flip is not a whole multiple of 200% (`staggered`), the mirrored
/// copies stop forming straight bands and the icon shows only the page direction of the mirror
/// ([`turned_flip_icons`]). The description names the grid rows or columns that the button flips,
/// wherever Shift X and Shift Y move them, and the page direction of the mirror, which swaps at a
/// quarter turn too. It adds "tilted with the grid" when the turn the layout applies
/// ([`craft_geom::rotate_deg`]) is more than a rounding tolerance away from a multiple of 90 degrees.
fn flip_look(rows: bool, horizontal: bool, angle: f64, staggered: bool) -> (&'static str, &'static str) {
    let angle = applied_turn(angle);
    let turned = nearer_quarter_turn(angle);
    let icon = if staggered {
        let [h, v] = turned_flip_icons(angle);
        if horizontal { h } else { v }
    } else {
        match (rows != turned, horizontal != turned) {
            (true, true) => FLIP_ROWS_LEFT_RIGHT_ICON,
            (true, false) => FLIP_ROWS_TOP_BOTTOM_ICON,
            (false, true) => FLIP_COLUMNS_LEFT_RIGHT_ICON,
            (false, false) => FLIP_COLUMNS_TOP_BOTTOM_ICON,
        }
    };
    let (on_axes, tilted) = match (rows, horizontal != turned) {
        (true, true) => {
            (tl_later!("Mirror every other grid row left to right"), tl_later!("Mirror every other grid row left to right, tilted with the grid"))
        }
        (true, false) => {
            (tl_later!("Mirror every other grid row top to bottom"), tl_later!("Mirror every other grid row top to bottom, tilted with the grid"))
        }
        (false, true) => (
            tl_later!("Mirror every other grid column left to right"),
            tl_later!("Mirror every other grid column left to right, tilted with the grid"),
        ),
        (false, false) => (
            tl_later!("Mirror every other grid column top to bottom"),
            tl_later!("Mirror every other grid column top to bottom, tilted with the grid"),
        ),
    };
    let [cos, sin, ..] = craft_geom::rotate_deg(angle).as_coeffs();
    let on_page_axes = sin.abs().min(cos.abs()) <= 1e-9;
    (icon, if on_page_axes { on_axes } else { tilted })
}

#[cfg(test)]
thread_local! { static SELECTED_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
thread_local! {
    /// The (options key, icon) of each flip button the panel showed.
    static SHOWN_FLIP_ICONS: std::cell::RefCell<Vec<(&'static str, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The key [`selected`] keeps its result for: document uid, revision, full selection and the preference
/// `repeaterResizeChangesCount`, which a Repeater without a Resize Changes Copy Count option of its own shows.
pub(crate) type InfoKey = (u64, u64, vectorcraft_doc::Selection, bool);

/// The first selected Repeater's options as `object.repeater.info` reports them.
fn selected(app: &mut VectorcraftApp) -> Option<Value> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision, st.selection.clone(), app.session.prefs.repeater_resize_changes_count);
    let preview = app.session.in_interaction();
    if !preview
        && let Some((cached, value)) = &app.canvas.repeater_info
        && *cached == key
    {
        return value.clone();
    }
    app.canvas.repeater_info = None;
    #[cfg(test)]
    SELECTED_READS.with(|n| n.set(n.get() + 1));
    let value = shown_id(app)
        .and_then(|id| app.session.execute("object.repeater.info", &json!({ "ids": [id] })).ok()?["repeaters"].as_array()?.first().cloned());
    if !preview {
        app.canvas.repeater_info = Some((key, value.clone()));
    }
    value
}

/// Whether a Repeater is selected.
pub(crate) fn any_selected(app: &mut VectorcraftApp) -> bool {
    selected(app).is_some()
}

/// Runs an engine command of the panel; its error shows in the status bar.
fn command(app: &mut VectorcraftApp, id: &str, params: Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// A labeled row: `label` (a catalog string with its colon) names the row and its control.
fn row(ui: &mut Ui, label: &str, body: impl FnMut(&mut Ui, &str)) {
    row_unless(ui, label, None, body);
}

/// A [`row`] whose label is dimmed while `off` gives a reason. The body dims its control with [`dimmed_for`].
fn row_unless(ui: &mut Ui, label: &str, off: Option<&'static str>, mut body: impl FnMut(&mut Ui, &str)) {
    let name = side_name(label);
    Field::new(name.clone()).enabled(off.is_none()).show(ui, |ui, _| body(ui, &name));
}

/// `control`, named `name`, as it is with no reason in `off`. With one, the control is dimmed and takes no edits, and
/// its tooltip and accessible description give the reason.
pub(crate) fn dimmed_for<P: Props>(control: P, name: &str, off: Option<&'static str>) -> P {
    match off {
        Some(reason) => control.enabled(false).description(reason).tooltip(TooltipSpec::new(name.to_owned()).disabled_text(reason)),
        None => control,
    }
}

/// A percentage or angle field: the number committed this pass.
fn number(ui: &mut Ui, name: &str, value: f64, unit: &'static str, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    number_unless(ui, name, value, unit, range, None)
}

/// A [`number`] field, dimmed while `off` gives a reason.
fn number_unless(
    ui: &mut Ui,
    name: &str,
    value: f64,
    unit: &'static str,
    range: std::ops::RangeInclusive<f64>,
    off: Option<&'static str>,
) -> Option<f64> {
    let field = NumberField::new(name.to_owned(), Bind::given(Some(value))).unit(unit).range(range);
    dimmed_for(field, name, off).show(ui).events.committed().copied().flatten()
}

/// The reason Scaled Path and Rotation give while [`follows_boundary_path`] is true.
const OWN_PATH_NOTE: &str = tl_later!("Set Shape to Line, Ellipse or Rectangle to use this option.");

/// Whether the copies follow the boundary's own path: Along Path with the Default shape. In Along Path,
/// Scaled Path and Rotation are enabled for the other shapes.
fn follows_boundary_path(layout: &str, path: &Value) -> bool {
    layout == "alongPath" && path["shape"].as_str().unwrap_or("default") == "default"
}

fn show_path_options(ui: &mut Ui, layout: &str, radial: bool, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    // One undo step per patch, which can set several options together.
    let mut edit = |fields: Value| edits.push(json!({ "pathOptions": fields }));
    let value = |key: &str| options[key].as_f64().unwrap_or(0.0);
    let mode = options["mode"].as_str().unwrap_or("distance");
    let placement = [
        Entry::new("distance".to_owned(), tl!("Distance")),
        Entry::new("nodes".to_owned(), tl!("Path Nodes")),
        Entry::new("nodesAndSegments".to_owned(), tl!("Nodes and Segment Centers")),
    ];
    let sunflower = layout == "sunflower";
    if !sunflower {
        row(ui, tl!("Mode:"), |ui, name| {
            let pick = Select::new(name.to_owned(), Bind::given(mode.to_owned()), &placement).show(ui);
            if let Some(selected) = pick.events.committed() {
                edit(json!({ "mode": selected }));
            }
        });
    }
    let wave = matches!(layout, "zigZag" | "waves");
    let shape = options["shape"].as_str().unwrap_or("default");
    if !wave && !radial {
        let presets = [
            Entry::new("default".to_owned(), tl!("Default")),
            Entry::new("line".to_owned(), tl!("Line")),
            Entry::new("ellipse".to_owned(), tl!("Ellipse")),
            Entry::new("rectangle".to_owned(), tl!("Rectangle")),
        ];
        row(ui, tl!("Shape:"), |ui, name| {
            let pick = Select::new(name.to_owned(), Bind::given(shape.to_owned()), &presets).show(ui);
            if let Some(selected) = pick.events.committed() {
                edit(json!({ "shape": selected }));
            }
        });
    }
    let along = layout == "alongPath";
    // ZigZag and Waves read Gap as the fixed segment gap only while Fixed Segments is 0 (automatic).
    let min_gap = if wave && value("fixedSegments") == 0.0 && options["fixedSegmentGap"] == true { MIN_FIXED_SEGMENT_GAP } else { 0.0 };
    // Sunflower does not read Mode.
    let by_nodes = (mode != "distance" && !sunflower).then(|| tl!("Set Mode to Distance to use this option."));
    let counted = (value("fixedCount") != 0.0).then(|| tl!("Set Fixed Count to 0 to use this option."));
    let distance_fields = [
        ("shift", tl!("Shift:"), !sunflower, by_nodes, -1e6..=1e6),
        ("spacing", tl!("Spacing:"), true, by_nodes.or(counted), 0.001..=1e6),
        ("gap", tl!("Gap:"), !along && !radial, None, min_gap..=1e6),
        ("amplitude", tl!("Amplitude:"), wave, None, 0.0..=1e6),
    ];
    // A Gap typed in the same pass as a Fixed Segment Gap click is committed first.
    let mut typed_gap = None;
    for (key, heading, show, off, range) in distance_fields {
        if show {
            row_unless(ui, heading, off, |ui, name| {
                let field = NumberField::length(name.to_owned(), Bind::given(Some(value(key))), lengths).range(range.clone());
                let out = dimmed_for(field, name, off).show(ui);
                if let Some(v) = out.events.committed().copied().flatten() {
                    if key == "gap" {
                        typed_gap = Some(v);
                    }
                    edit(json!({ key: v }));
                }
            });
        }
    }
    row(ui, tl!("Copy Scale:"), |ui, name| {
        if let Some(v) = number(ui, name, value("scaling"), "%", 0.0..=1000.0) {
            edit(json!({ "scaling": v }));
        }
    });
    if wave {
        row(ui, tl!("Frequency:"), |ui, name| {
            if let Some(v) = number(ui, name, value("frequency"), "", 0.1..=256.0) {
                edit(json!({ "frequency": v }));
            }
        });
    }
    // A Fixed Segments count typed in the same pass as a Fixed Segment Gap click is committed first.
    let mut typed_segments = None;
    for (key, heading, show, off, max) in [
        ("fixedCount", tl!("Fixed Count (0 = Auto):"), true, by_nodes, 10_000.0),
        ("fixedStripes", tl!("Fixed Stripes (0 = Auto):"), layout == "offsetPath", None, 1024.0),
        ("fixedSegments", tl!("Fixed Segments (0 = Auto):"), wave, None, 1024.0),
    ] {
        if show {
            row_unless(ui, heading, off, |ui, name| {
                if let Some(v) = number_unless(ui, name, value(key), "", 0.0..=max, off) {
                    let count = v.round() as u32;
                    if key == "fixedSegments" {
                        typed_segments = Some(count);
                    }
                    // Going back to automatic segments makes a fixed segment gap read Gap again, so
                    // a gap below the minimum is raised in the same edit.
                    let raise = key == "fixedSegments"
                        && count == 0
                        && options["fixedSegmentGap"] == true
                        && typed_gap.unwrap_or_else(|| value("gap")) < MIN_FIXED_SEGMENT_GAP;
                    edit(if raise { json!({ key: count, "gap": MIN_FIXED_SEGMENT_GAP }) } else { json!({ key: count }) });
                }
            });
        }
    }
    let own_path = follows_boundary_path(layout, options).then(|| tl!(OWN_PATH_NOTE));
    let unsized_shape = (!matches!(shape, "ellipse" | "rectangle")).then(|| tl!("Set Shape to Ellipse or Rectangle to use this option."));
    for (key, heading, show, off) in [
        ("rotateByPath", tl!("Rotate by Path"), true, None),
        ("scaledPath", tl!("Scaled Path"), !radial && !wave, own_path),
        ("proportionalScaling", tl!("Proportional Scaling"), !radial && !wave, unsized_shape),
        ("fixedSegmentGap", tl!("Fixed Segment Gap"), wave || (radial && !sunflower && !matches!(layout, "shapes" | "swirlingLines")), None),
    ] {
        if show {
            let check = Checkbox::new(Bind::given(options[key] == true)).label(heading).id_salt(key);
            let check = dimmed_for(check, heading, off).show(ui);
            if let Some(&on) = check.events.committed() {
                // In ZigZag and Waves with automatic segments a fixed segment gap needs a positive
                // path gap, so turning it on raises a zero gap with it. Radial layouts read the
                // radial gap and keep the path gap.
                let current = typed_gap.unwrap_or_else(|| value("gap"));
                let automatic = typed_segments.map_or(value("fixedSegments") == 0.0, |count| count == 0);
                let gap = (key == "fixedSegmentGap" && wave && automatic && on && current < MIN_FIXED_SEGMENT_GAP).then_some(MIN_FIXED_SEGMENT_GAP);
                edit(match gap {
                    Some(gap) => json!({ key: on, "gap": gap }),
                    None => json!({ key: on }),
                });
            }
        }
    }
}

fn show_radial_options(ui: &mut Ui, layout: &str, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    let mut edit = |key: &str, value: Value| edits.push(json!({ "radialOptions": { key: value } }));
    let value = |key: &str| options[key].as_f64().unwrap_or(0.0);
    let rings = layout == "concentric";
    let polygonal = layout == "polygonalSpiral";
    let offset = layout == "offsetSpiral";
    let swirling = layout == "swirlingLines";
    let sunflower = layout == "sunflower";
    for (key, heading, default, choices, show) in [
        (
            "shape",
            tl!("Shape:"),
            "circle",
            vec![
                Entry::new("circle".to_owned(), tl!("Circle")),
                Entry::new("square".to_owned(), tl!("Square")),
                Entry::new("triangle".to_owned(), tl!("Triangle")),
            ],
            offset,
        ),
        (
            "sideShape",
            tl!("Side Shape:"),
            "straight",
            vec![Entry::new("straight".to_owned(), tl!("Straight")), Entry::new("curved".to_owned(), tl!("Curved"))],
            polygonal,
        ),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                let pick = Select::new(name.to_owned(), Bind::given(options[key].as_str().unwrap_or(default).to_owned()), &choices).show(ui);
                if let Some(picked) = pick.events.committed() {
                    edit(key, json!(picked));
                }
            });
        }
    }
    for (key, heading, show, range) in
        [("innerRadius", tl!("Inner Radius:"), true, 0.0..=1e6), ("gap", tl!("Gap:"), !sunflower && !swirling, 0.001..=1e6)]
    {
        if show {
            row(ui, heading, |ui, name| {
                let out = NumberField::length(name.to_owned(), Bind::given(Some(value(key))), lengths).range(range.clone()).show(ui);
                if let Some(v) = out.events.committed().copied().flatten() {
                    edit(key, json!(v));
                }
            });
        }
    }
    let straight = (options["sideShape"] != "curved").then(|| tl!("Set Side Shape to Curved to use this option."));
    for (key, heading, show, off, unit, range) in [
        ("ringShift", tl!("Ring Shift:"), rings, None, "°", -360.0..=360.0),
        ("innerTurns", tl!("Inner Turns:"), offset, None, "", 0.0..=1000.0),
        ("decay", tl!("Decay:"), polygonal || offset || layout == "spiral", None, "", -4.0..=4.0),
        ("bending", tl!("Bending:"), polygonal, straight, "%", -100.0..=100.0),
        ("spinning", tl!("Spinning:"), polygonal, None, "°", -360.0..=360.0),
        ("corner", tl!("Corner:"), polygonal, None, "%", 0.0..=50.0),
        ("twirl", tl!("Twirl:"), swirling, None, "°", -23040.0..=23040.0),
        ("stretch", tl!("Stretch:"), swirling, None, "", -4.0..=4.0),
        ("density", tl!("Density:"), sunflower, None, "", 0.125..=8.0),
    ] {
        if show {
            row_unless(ui, heading, off, |ui, name| {
                if let Some(v) = number_unless(ui, name, value(key), unit, range.clone(), off) {
                    edit(key, json!(v));
                }
            });
        }
    }
    for (key, heading, show, range) in [
        ("fixedRings", tl!("Fixed Rings (0 = Auto):"), rings, 0.0..=f64::from(u32::MAX)),
        ("sides", tl!("Sides:"), polygonal, 3.0..=128.0),
        ("arms", tl!("Arms:"), swirling, 1.0..=256.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, value(key), "", range.clone()) {
                    edit(key, json!(v.round() as u32));
                }
            });
        }
    }
    for (key, heading, show) in [
        ("insertCenter", tl!("Insert at Center"), rings),
        ("clockwise", tl!("Clockwise"), polygonal || offset || layout == "spiral"),
        ("reversed", tl!("Reversed"), offset),
        ("absoluteSpacing", tl!("Absolute Spacing"), sunflower),
    ] {
        if show {
            let check = Checkbox::new(Bind::given(options[key] == true)).label(heading).id_salt(key).show(ui);
            if let Some(on) = check.events.committed() {
                edit(key, json!(on));
            }
        }
    }
}

fn show_scatter_options(ui: &mut Ui, layout: &str, info: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    let options = &info["scatterOptions"];
    for (key, heading, show, range) in [
        ("count", tl!("Count:"), true, 1.0..=100_000.0),
        ("seed", tl!("Random Seed:"), true, 0.0..=f64::from(u32::MAX)),
        ("baseX", tl!("Base X:"), layout == "halton", 2.0..=257.0),
        ("baseY", tl!("Base Y:"), layout == "halton", 2.0..=257.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, options[key].as_f64().unwrap_or(0.0), "", range.clone()) {
                    edits.push(json!({ "scatterOptions": {key: v.round() as u32} }));
                }
            });
        }
    }
    row(ui, tl!("Minimum Separation:"), |ui, name| {
        let value = options["minimumSeparation"].as_f64().unwrap_or(0.0);
        let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).range(0.0..=1e6).show(ui);
        if let Some(v) = out.events.committed().copied().flatten() {
            edits.push(json!({ "scatterOptions": { "minimumSeparation": v } }));
        }
    });
    row(ui, tl!("Copy Scale:"), |ui, name| {
        let value = info["pathOptions"]["scaling"].as_f64().unwrap_or(100.0);
        if let Some(v) = number(ui, name, value, "%", 0.0..=1000.0) {
            edits.push(json!({ "pathOptions": { "scaling": v } }));
        }
    });
    if Button::new(tl!("Randomize")).show(ui).clicked() {
        edits.push(json!({ "randomize": true }));
    }
}

pub(crate) fn selected_template(app: &VectorcraftApp) -> Option<u64> {
    let state = app.session.active()?;
    let mut groups = state.selection.objects.iter().filter(|id| {
        matches!(state.doc.node(**id).map(|node| &node.kind), Some(vectorcraft_doc::NodeKind::Group { children, .. })
            if children.iter().any(|child| child.visible && !child.is_clipping_path() && vectorcraft_doc::repeater_template::template_name(child).is_some()))
    });
    let group = groups.next()?;
    groups.next().is_none().then_some(group.0)
}

fn show_shape_options(ui: &mut Ui, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    let mode = options["guide"].as_str().unwrap_or("circle");
    let choices = [
        Entry::new("circle".to_owned(), tl!("Circle")),
        Entry::new("rectangle".to_owned(), tl!("Rectangle")),
        Entry::new("boundary".to_owned(), tl!("Boundary")),
    ];
    row(ui, tl!("Shape:"), |ui, name| {
        if let Some(value) = Select::new(name.to_owned(), Bind::given(mode.to_owned()), &choices).show(ui).events.committed() {
            edits.push(json!({ "shapeOptions": { "guide": value } }));
        }
    });
    for (key, label, range) in [("radius", tl!("Radius (0 = Auto):"), 0.0..=1e6), ("ringSpacing", tl!("Ring Spacing:"), -1e6..=1e6)] {
        row(ui, label, |ui, name| {
            let value = options[key].as_f64().unwrap_or_default();
            let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).range(range.clone()).show(ui);
            edits.extend(out.events.committed().copied().flatten().map(|v| json!({ "shapeOptions": { key: v } })));
        });
    }
    row(ui, tl!("Rings (0 = Auto):"), |ui, name| {
        let value = options["rings"].as_f64().unwrap_or_default();
        edits.extend(number(ui, name, value, "", 0.0..=1024.0).map(|v| json!({ "shapeOptions": { "rings": v.round() as u32 } })));
    });
}

fn show_recursion_options(ui: &mut Ui, info: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    let options = &info["recursionOptions"];
    let minimum = options["minSize"].as_f64().unwrap_or(4.0);
    let maximum = options["maxSize"].as_f64().unwrap_or(32.0);
    for (key, label, value, range) in
        [("minSize", tl!("Minimum Tile Size:"), minimum, 0.001..=maximum), ("maxSize", tl!("Maximum Tile Size:"), maximum, minimum..=1e6)]
    {
        row(ui, label, |ui, name| {
            let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).range(range.clone()).show(ui);
            edits.extend(out.events.committed().copied().flatten().map(|v| json!({ "recursionOptions": { key: v } })));
        });
    }
    row(ui, tl!("Tolerance:"), |ui, name| {
        let value = options["tolerance"].as_f64().unwrap_or(0.1) * 100.0;
        edits.extend(number(ui, name, value, "%", 0.0..=100.0).map(|v| json!({ "recursionOptions": { "tolerance": v / 100.0 } })));
    });
    row(ui, tl!("Copy Scale:"), |ui, name| {
        let value = info["pathOptions"]["scaling"].as_f64().unwrap_or(100.0);
        edits.extend(number(ui, name, value, "%", 0.0..=1000.0).map(|v| json!({ "pathOptions": { "scaling": v } })));
    });
    let out = Checkbox::new(Bind::given(options["sampleColors"] == true)).label(tl!("Sample Colors")).id_salt("sampleColors").show(ui);
    edits.extend(out.events.committed().map(|on| json!({ "recursionOptions": { "sampleColors": on } })));
}

pub(crate) fn layout_option(ui: &mut Ui, layout: &str, path: &Value, has_template: bool, template: Option<u64>) -> Option<Value> {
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

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(r) = selected(app) else {
        idle(app, ui);
        return;
    };
    let num = |key: &str| r[key].as_f64().unwrap_or(0.0);
    let flag = |key: &str| r[key].as_bool().unwrap_or(false);
    let lengths = general_lengths(app);
    let linked = app.session.prefs.constrain_proportions;
    let mut link = None;
    // The changes of this pass, applied in order once the rows are drawn.
    let mut edits: Vec<Value> = vec![];
    let mut run: Option<&'static str> = None;
    let template = selected_template(app);
    let (actions, make_reason) = actions_enabled(app, true);
    FieldGroup::new(tl!("Repeater")).id_salt(r["id"].as_u64()).show(ui, |ui, _| {
        let layout = r["geometry"].as_str().unwrap_or("grid");
        let has_template = r["templateAreas"].as_u64().is_some_and(|count| count > 0);
        edits.extend(layout_option(ui, layout, &r["pathOptions"], has_template, template));
        if layout == "grid" {
            let (w, h) = (num("extentW"), num("extentH"));
            Row::new().bracket(Bracket::Unlinked).show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| {
                    for (key, label, value, other, ratio) in
                        [("extentW", tl!("Extent W:"), w, "extentH", h / w), ("extentH", tl!("Extent H:"), h, "extentW", w / h)]
                    {
                        row(ui, label, |ui, name| {
                            let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).show(ui);
                            // A hex grid sets the other extent from the shapes' own proportions.
                            let keep = (linked || out.submit_mods.cmd) && r["hexGrid"] == "none";
                            if let Some(v) = out.events.committed().copied().flatten() {
                                edits.push(if keep && ratio.is_finite() { json!({ key: v, other: v * ratio }) } else { json!({ key: v }) });
                            }
                        });
                    }
                });
                link = link_toggle(tl!("Constrain Width and Height Proportions"), Bind::given(linked)).show(ui).value().copied();
            });
            let hex = r["hexGrid"].as_str().unwrap_or("none");
            row(ui, tl!("Hex Grid:"), |ui, name| {
                let layouts = hex_grids().map(|(id, name)| Entry::new(id.to_owned(), name));
                let pick = Select::new(name.to_owned(), Bind::given(hex.to_owned()), &layouts).show(ui);
                edits.extend(pick.events.committed().map(|id| json!({ "hexGrid": id })));
            });
            if hex != "none" {
                row(ui, tl!("Gap:"), |ui, name| {
                    let out = NumberField::length(name.to_owned(), Bind::given(Some(num("hexGap"))), lengths).show(ui);
                    edits.extend(out.events.committed().copied().flatten().map(|v| json!({ "hexGap": v })));
                });
            }
            for (key, label) in [("spaceX", tl!("Space X:")), ("spaceY", tl!("Space Y:"))] {
                row(ui, label, |ui, name| {
                    let out = NumberField::length(name.to_owned(), Bind::given(Some(num(key))), lengths).show(ui);
                    edits.extend(out.events.committed().copied().flatten().map(|v| json!({ key: v })));
                });
            }
            for (key, label) in [("shiftX", tl!("Shift X:")), ("shiftY", tl!("Shift Y:"))] {
                row(ui, label, |ui, name| edits.extend(number(ui, name, num(key), "%", -1000.0..=1000.0).map(|v| json!({ key: v }))));
            }
            row(ui, tl!("Content:"), |ui, name| edits.extend(number(ui, name, num("content"), "%", 0.0..=1000.0).map(|v| json!({ "content": v }))));
            row(ui, tl!("Angle:"), |ui, name| edits.extend(number(ui, name, num("angle"), "°", -360.0..=360.0).map(|v| json!({ "angle": v }))));
            for (key, label) in [("fixedTileCount", tl!("Fixed Tile Count")), ("verticalFirst", tl!("Vertical First"))] {
                let out = Checkbox::new(Bind::given(flag(key))).label(label).id_salt(key).show(ui);
                edits.extend(out.events.committed().map(|on| json!({ key: on })));
            }
            let label = tl!(RESIZE_COUNT);
            let note = tl!(RESIZE_COUNT_NOTE);
            let check = Checkbox::new(Bind::given(flag("resizeChangesCount")))
                .label(label)
                .id_salt("resizeChangesCount")
                .tooltip(format!("{label}\n{note}"))
                .description(note);
            let off = has_template.then(|| tl!(RESIZE_COUNT_TEMPLATE_NOTE));
            let out = dimmed_for(check, label, off).show(ui);
            edits.extend(out.events.committed().map(|on| json!({ "resizeChangesCount": on })));
            let toned = flag("rotateByTone") && num("toneRotation") != 0.0;
            let distorted = flag("distorted");
            let rows_staggered = num("shiftY") % 200.0 != 0.0;
            let columns_staggered = num("shiftX") % 200.0 != 0.0;
            Row::new().show(ui, |ui, _| {
                for (key, label, rows, horizontal) in FLIPS {
                    let label = tl!(label);
                    let staggered = if rows { rows_staggered } else { columns_staggered };
                    let (icon, description) = flip_look(rows, horizontal, num("angle"), staggered);
                    let mut description = tl!(description).to_owned();
                    if FLIPS.iter().any(|&(other, ..)| other != key && flag(other)) {
                        description.push('\n');
                        description.push_str(tl!(FLIP_COMBINE_NOTE));
                    }
                    if toned {
                        description.push('\n');
                        description.push_str(tl!(FLIP_TONE_NOTE));
                    }
                    if distorted {
                        description.push('\n');
                        description.push_str(tl!(FLIP_DISTORTED_NOTE));
                    }
                    #[cfg(test)]
                    SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().push((key, icon)));
                    let out = ToggleButton::new(label, Bind::given(flag(key)))
                        .icon(IconId::new(icon))
                        .icon_only()
                        .tooltip(format!("{label}\n{description}"))
                        .description(description)
                        .show(ui);
                    edits.extend(out.events.committed().map(|on| json!({ key: on })));
                }
            });
        } else {
            let geometry = serde_json::from_value::<vectorcraft_doc::repeater::RepeaterGeometry>(r["geometry"].clone()).unwrap_or_default();
            if layout == "shapes" {
                show_shape_options(ui, &r["shapeOptions"], lengths, &mut edits);
                show_path_options(ui, layout, true, &r["pathOptions"], lengths, &mut edits);
            } else if layout == "recursion" {
                show_recursion_options(ui, &r, lengths, &mut edits);
            } else if layout == "template" {
                let label = tl!("Use Selected Template Group");
                let off = template.is_none().then(|| tl!("Select one group that has named template areas."));
                if dimmed_for(Button::new(label), label, off).show(ui).clicked()
                    && let Some(id) = template
                {
                    edits.push(json!({ "templateId": id }));
                }
            } else if geometry.is_scatter() {
                show_scatter_options(ui, layout, &r, lengths, &mut edits);
            } else {
                let radial = geometry.is_radial();
                show_path_options(ui, layout, radial, &r["pathOptions"], lengths, &mut edits);
                if radial {
                    show_radial_options(ui, layout, &r["radialOptions"], lengths, &mut edits);
                }
            }
            let own_path = follows_boundary_path(layout, &r["pathOptions"]).then(|| tl!(OWN_PATH_NOTE));
            row_unless(ui, tl!("Rotation:"), own_path, |ui, name| {
                edits.extend(number_unless(ui, name, num("angle"), "°", -360.0..=360.0, own_path).map(|v| json!({ "angle": v })));
            });
        }
        row(ui, tl!("Copy Rotation:"), |ui, name| {
            edits.extend(number(ui, name, num("copyRotation"), "°", -360.0..=360.0).map(|v| json!({ "copyRotation": v })));
        });
        let clip = Checkbox::new(Bind::given(flag("clipped"))).label(tl!("Clipped Content")).id_salt("clipped").show(ui);
        edits.extend(clip.events.committed().map(|on| json!({ "clipped": on })));
        let modes = [Entry::new("none", tl!("None")), Entry::new("backdropContent", tl!("Backdrop Content"))];
        for (key, heading) in [("colorizer", tl!("Colorizer:")), ("scaling", tl!("Scaling:"))] {
            row(ui, heading, |ui, name| {
                let mode = if r[key] == "backdropContent" { "backdropContent" } else { "none" };
                let selected = Select::new(name.to_owned(), Bind::given(mode), &modes).show(ui).events.committed().copied();
                edits.extend(selected.map(|v| json!({ key: v })));
            });
        }
        let unscaled = (r["scaling"] != "backdropContent").then(|| tl!("Set Scaling to Backdrop Content to use this option."));
        for (key, heading) in [("scaleMin", tl!("Scale Min:")), ("scaleMax", tl!("Scale Max:"))] {
            row_unless(ui, heading, unscaled, |ui, name| {
                edits.extend(number_unless(ui, name, num(key), "%", 0.0..=1000.0, unscaled).map(|v| json!({ key: v })));
            });
        }
        let rotate = flag("rotateByTone");
        let out = Checkbox::new(Bind::given(rotate)).label(tl!("Rotate by Tone")).show(ui);
        edits.extend(out.events.committed().map(|on| json!({ "rotateByTone": on })));
        let unturned = (!rotate).then(|| tl!("Turn on Rotate by Tone to use this option."));
        row_unless(ui, tl!("Tone Rotation:"), unturned, |ui, name| {
            edits.extend(number_unless(ui, name, num("toneRotation"), "°", -360.0..=360.0, unturned).map(|v| json!({ "toneRotation": v })));
        });
        let copies = r["copies"].as_u64().unwrap_or(0);
        Text::new(if copies == 1 { tl!("1 copy").to_owned() } else { format!("{copies} {}", tl!("copies")) }).shade(Shade::Muted).show(ui);
        Divider::horizontal().show(ui);
        run = action_row(ui, actions, make_reason.as_ref(), None);
    });
    for mut patch in edits {
        patch["ids"] = json!([r["id"]]);
        command(app, "object.repeater.options", patch);
    }
    if let Some(on) = link {
        super::transform::set_pref(app, "constrainProportions", on);
    }
    if let Some(id) = run {
        run_action(app, id, Some(&r));
    }
}

/// No Repeater selected: how to make one, the Repeater tool, what new Repeaters start with as their
/// [`RESIZE_COUNT`] option and the footer's icon buttons.
fn idle(app: &mut VectorcraftApp, ui: &mut Ui) {
    Text::new(tl!(
        "Select the shapes to repeat and a path for them to fill, then click Make. Or select the shapes, choose the Repeater tool and click the path."
    ))
    .shade(Shade::Muted)
    .show(ui);
    let tool = app.session.active().is_some();
    let no_document = vectorcraft_engine::cmd::has_doc(&app.session).err();
    let template = selected_template(app).filter(|_| selection_len(app) >= 3);
    let (actions, make_reason) = actions_enabled(app, false);
    let mut run = None;
    Row::new().show(ui, |ui, _| {
        if Button::new(tl!("Repeater Tool")).enabled(tool).show(ui).clicked() {
            run = Some(("object.repeater.tool", json!({})));
        }
        if let Some(id) = template
            && Button::new(tl!("Make Template Repeater")).show(ui).clicked()
        {
            run = Some(("object.repeater.make", json!({ "geometry": "template", "templateId": id })));
        }
    });
    let label = tl!(RESIZE_COUNT);
    let note = tl!("Sets how new Repeaters start. Select a Repeater to change it for that one.");
    let starts = Checkbox::new(Bind::given(app.session.prefs.repeater_resize_changes_count))
        .label(label)
        .id_salt("resizeChangesCount")
        .tooltip(format!("{label}\n{note}"))
        .description(note)
        .show(ui);
    if let Some(on) = starts.events.committed() {
        run = Some(("prefs.set", json!({ "key": "repeaterResizeChangesCount", "value": on })));
    }
    Divider::horizontal().show(ui);
    let action = action_row(ui, actions, make_reason.as_ref(), no_document.as_deref());
    if let Some((id, params)) = run {
        command(app, id, params);
    }
    if let Some(id) = action {
        run_action(app, id, None);
    }
}

/// The command of the footer's Make button.
const MAKE: &str = "object.repeater.make";

/// The command of the footer's Convert to Symbol Set button and of the panel menu's row.
const TO_SYMBOL_SET: &str = "object.repeater.toSymbolSet";

/// The footer's icon buttons, in their order: (label, icon, command). Make acts on the selection;
/// the others act on the Repeater the panel shows.
const ACTIONS: [(&str, &str, &str); 5] = [
    ("Make", "dc-repeater", MAKE),
    ("Release", "dc-repeat-release", "object.repeat.release"),
    ("Options…", "dc-options", "object.repeat.options"),
    ("Expand", "dc-repeat-expand", "object.repeat.expand"),
    ("Convert to Symbol Set", "dc-repeater-symbol-set", TO_SYMBOL_SET),
];

/// Which of [`ACTIONS`] can run: Make while its command is available and Make Repeater can make a
/// Repeater from the selection ([`make_eligible`]), the others while the panel shows a Repeater
/// (`shown`). Also the translated reason when Make refuses the selection or is waiting for an active edit to finish.
fn actions_enabled(app: &mut VectorcraftApp, shown: bool) -> ([bool; 5], Option<Label>) {
    let interacting = app.session.in_interaction();
    let available = crate::menus::control_enabled(app, MAKE);
    let make = if available { make_eligible(app) } else { None };
    let make_reason = match make {
        Some(Err(reason)) => Some(crate::i18n::msg(reason).into()),
        // During an interaction `make_eligible` does not check, and no result is kept for this document yet.
        None if available && interacting => Some(tl!("Finish the active edit first.").into()),
        _ => None,
    };
    ([matches!(make, Some(Ok(()))), shown, shown, shown, shown], make_reason)
}

#[cfg(test)]
thread_local! { static MAKE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// The key [`make_eligible`] keeps its result for: document uid, revision, full selection,
/// plug-in revision and the settings the make starts from.
pub(crate) type MakeKey = (u64, u64, vectorcraft_doc::Selection, u64, vectorcraft_engine::cmd::RepeaterStartKey);

/// [`vectorcraft_engine::cmd::can_make_repeater`] for the active document's selection, kept for
/// its [`MakeKey`]. During an interaction the check
/// does not run and the result kept for the active document stands. `None` with no document open,
/// or during an interaction with no result kept for the active document. The latter case leaves
/// Make dimmed until the edit finishes.
fn make_eligible(app: &mut VectorcraftApp) -> Option<&Result<(), String>> {
    let st = app.session.active()?;
    if app.session.in_interaction() {
        return app.canvas.repeater_make.as_ref().filter(|(cached, _)| cached.0 == st.uid).map(|(_, value)| value);
    }
    let start = vectorcraft_engine::cmd::repeater_start_key(&app.session);
    let key: MakeKey = (st.uid, st.revision, st.selection.clone(), vectorcraft_render::effects::plugin_revision(), start);
    if app.canvas.repeater_make.as_ref().is_none_or(|(cached, _)| *cached != key) {
        #[cfg(test)]
        MAKE_READS.with(|n| n.set(n.get() + 1));
        let value = vectorcraft_engine::cmd::can_make_repeater(&app.session);
        app.canvas.repeater_make = Some((key, value));
    }
    app.canvas.repeater_make.as_ref().map(|(_, value)| value)
}

/// The footer's row of [`ACTIONS`], each on as `enabled` says. A dimmed button's tooltip gives the
/// reason. The engine's `no_document` reason takes priority, followed for Make by the translated
/// `make_reason` when the selection is refused or an active edit must finish. Returns the command
/// of the button clicked, for the caller to run after the panel's rows.
fn action_row(ui: &mut Ui, enabled: [bool; 5], make_reason: Option<&Label>, no_document: Option<&str>) -> Option<&'static str> {
    let mut clicked = None;
    Row::new().show(ui, |ui, _| {
        for ((label, icon, id), on) in ACTIONS.into_iter().zip(enabled) {
            let label = tl!(label);
            let tip = TooltipSpec::new(label);
            let tip = match (no_document, id, make_reason) {
                (Some(reason), _, _) => tip.disabled_text(crate::i18n::msg(reason)),
                (None, MAKE, Some(reason)) => tip.disabled_text(reason.clone()),
                (None, MAKE, None) => tip.disabled_text(tl!("Select the shapes to repeat and a path for them to fill.")),
                _ => tip.disabled_text(tl!("Select a Repeater.")),
            };
            if IconButton::new(IconId::new(icon)).label(label).tooltip(tip).enabled(on).show(ui).clicked() {
                clicked = Some(id);
            }
        }
    });
    clicked
}

/// Runs the footer button command `id`: Make on the selection; Options… (the Repeater Style dialog),
/// Release, Expand and Convert to Symbol Set on the Repeater the panel shows, `shown`.
fn run_action(app: &mut VectorcraftApp, id: &str, shown: Option<&Value>) {
    match (id, shown) {
        (MAKE, _) => command(app, MAKE, json!({})),
        ("object.repeat.options", Some(_)) => {
            crate::menus::invoke(app, id, json!({}));
        }
        (_, Some(r)) => command(app, id, json!({ "ids": [r["id"]] })),
        (_, None) => {}
    }
}

/// The panel menu's rows that no catalog command names, run by [`run`]: Save Geometry Style… and
/// Save Geometry Preset….
const SAVE_STYLE: &str = "ui.repeater.saveGeometryStyle";
const SAVE_PRESET: &str = "ui.repeater.saveGeometryPreset";

/// The id of the Repeater the panel shows: the first one selected, in the order
/// `object.repeater.info` lists them. The fields, the footer and the panel menu act on it.
fn shown_id(app: &VectorcraftApp) -> Option<u64> {
    let doc = &app.session.active()?.doc;
    vectorcraft_engine::cmd::selected_repeats(&app.session)
        .into_iter()
        .find(|id| {
            matches!(doc.node(*id).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Repeat(spec)) if matches!(spec.kind, vectorcraft_doc::RepeatKind::Repeater(_)))
        })
        .map(|id| id.0)
}

/// The names saved in the geometry `scope`: `style` for the document's styles, `preset` for the
/// presets in the preferences.
fn saved_names(app: &VectorcraftApp, scope: &str) -> Vec<String> {
    match scope {
        "style" => app.session.active().map(|st| st.doc.repeater_styles.keys().cloned().collect()).unwrap_or_default(),
        _ => app.session.prefs.repeater_presets.keys().cloned().collect(),
    }
}

/// One row of the panel menu: a command row with the state it shows, a separator, or a submenu of
/// saved geometry.
enum MenuLine {
    Command(CommandRef, CommandState),
    Separator,
    /// A submenu, by its label, of the geometry saved in a scope (`style` or `preset`, as
    /// [`saved_names`] reads them) that its rows apply, dimmed while it has no rows.
    Saved(&'static str, &'static str),
}

/// The panel menu in its order, each command row with its state: one list for [`menu_rows`] and
/// [`menu_states`], so each command and its state use the same ID and parameters. Each command
/// carries `shown` as its target ID, or a null ID while dimmed with no Repeater shown.
/// Only [`menu_rows`] lists the saved names.
fn menu_lines(app: &VectorcraftApp, shown: Option<u64>) -> Vec<MenuLine> {
    let on = shown.is_some();
    let row = |id: &str, params: Value, enabled: bool, label: &str| {
        MenuLine::Command(CommandRef::with_params(id, params), CommandState::new().enabled(enabled).title(label))
    };
    let target = json!({ "id": shown });
    vec![
        row(SAVE_STYLE, target.clone(), on, tl!("Save Geometry Style…")),
        row(SAVE_PRESET, target.clone(), on, tl!("Save Geometry Preset…")),
        MenuLine::Saved(tl!("Apply Geometry Style"), "style"),
        MenuLine::Saved(tl!("Apply Geometry Preset"), "preset"),
        MenuLine::Separator,
        row("object.repeater.geometry.copy", target.clone(), on, tl!("Copy Geometry")),
        row("object.repeater.geometry.paste", target, on && app.session.has_repeater_geometry(), tl!("Paste Geometry")),
        MenuLine::Separator,
        row(TO_SYMBOL_SET, json!({ "ids": shown.map(|id| [id]) }), on, tl!("Convert to Symbol Set")),
    ]
}

/// The panel menu's rows. A saved name's row shows the name as it was saved and has no command
/// state of its own: the row is there only while the panel shows a Repeater, so it is on.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let shown = shown_id(app);
    menu_lines(app, shown)
        .into_iter()
        .map(|line| match line {
            MenuLine::Command(command, _) => PanelRow::Command(command),
            MenuLine::Separator => PanelRow::Separator,
            MenuLine::Saved(label, scope) => {
                let Some(id) = shown else { return PanelRow::SubmenuEnabled(label.into(), false, vec![]) };
                let rows: Vec<_> = saved_names(app, scope)
                    .into_iter()
                    .map(|name| {
                        let command = CommandRef::with_params("object.repeater.geometry.apply", json!({ "id": id, "name": name, "scope": scope }));
                        PanelRow::Labelled(name.replace('&', "&&").into(), command)
                    })
                    .collect();
                if rows.is_empty() { PanelRow::SubmenuEnabled(label.into(), false, rows) } else { PanelRow::Submenu(label.into(), rows) }
            }
        })
        .collect()
}

/// The enabled states and titles of the panel menu's command rows. The saved names' rows need none.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for line in menu_lines(app, shown_id(app)) {
        if let MenuLine::Command(command, state) = line {
            states.set(command, state);
        }
    }
}

/// Opens a name dialog to save the geometry of the Repeater named by `params.id` in the active
/// document. Null parameters or an object with a missing or null ID use the shown Repeater.
/// Other parameter types and invalid targets return an error before opening a dialog.
/// OK saves only while the original document is active (`__doc`).
/// `None` for commands other than Save Geometry Style… and Save Geometry Preset….
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let (scope, heading, base) = match id {
        SAVE_STYLE => ("style", "Save Geometry Style", "Geometry Style"),
        SAVE_PRESET => ("preset", "Save Geometry Preset", "Geometry Preset"),
        _ => return None,
    };
    let repeater = match params.get("id") {
        None if !params.is_null() && !params.is_object() => None,
        None | Some(Value::Null) => shown_id(app),
        Some(id) => id.as_u64(),
    };
    let target = repeater.zip(app.session.active()).filter(|(id, st)| {
        matches!(st.doc.node(vectorcraft_doc::NodeId(*id)).map(|n| &n.kind),
            Some(vectorcraft_doc::NodeKind::Repeat(spec)) if matches!(spec.kind, vectorcraft_doc::RepeatKind::Repeater(_)))
    });
    let Some((repeater, st)) = target else {
        return Some(Err(tl!("Select a Repeater.").to_owned()));
    };
    let doc = st.uid;
    // The first free "<base> N", as Save Gradient Preset… suggests one.
    let names = saved_names(app, scope);
    let name = (1..).map(|n| format!("{base} {n}")).find(|n| !names.contains(n)).unwrap_or_default();
    let params = json!({ "name": name, "__params": { "id": repeater, "scope": scope }, "__doc": doc });
    Some(app.run("ui.paramDialog", json!({ "command": "object.repeater.geometry.save", "label": heading, "params": params })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_engine::Session;

    /// A panel over a non-square source and a 100 point boundary made into a Repeater.
    fn panel() -> Panel {
        panel_with(show)
    }

    /// Draws a panel over the same Repeater with the supplied drawing function.
    fn panel_with(draw: fn(&mut VectorcraftApp, &mut Ui)) -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        Panel::new(app, draw)
    }

    fn option(panel: &Panel, key: &str) -> Value {
        let mut app = panel.app();
        selected(&mut app).unwrap()[key].clone()
    }

    #[test]
    fn ring_spacing_edits_only_the_shape_options() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry":"shapes","shapeOptions":{"rings":2}})).unwrap();
        panel.frame();
        let spacing = option(&panel, "shapeOptions")["ringSpacing"].clone();
        let path = option(&panel, "pathOptions");
        panel.type_into("Ring Spacing", "18");
        assert_eq!(option(&panel, "shapeOptions")["ringSpacing"], 18.0);
        assert_eq!(option(&panel, "shapeOptions")["rings"], 2);
        assert_eq!(option(&panel, "pathOptions"), path);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "shapeOptions")["ringSpacing"], spacing);
    }

    #[test]
    fn repeater_review_linked_edit_targets_only_the_displayed_repeater() {
        let mut panel = panel();
        let first = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("edit.duplicate", json!({"dx":200})).unwrap();
        let second = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("object.repeater.options", json!({"extentW":10,"extentH":20})).unwrap();
        panel.app().run("select.all", json!({})).unwrap();
        let displayed = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        let other = if displayed == first { second } else { first };
        panel.app().session.prefs.constrain_proportions = true;
        let before = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap().clone();
        panel.frame();
        panel.type_into("Extent W", "30");
        assert_eq!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap(), &before);
        assert_eq!(option(&panel, "extentW"), json!(30.0));
    }

    #[test]
    fn repeater_review_repeat_options_keeps_a_visible_panel_open() {
        let panel = panel();
        let mut app = panel.app();
        crate::panel_docking::reveal_panel(&mut app, ID).unwrap();
        assert!(crate::panel_docking::visible(&app, ID));
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        assert!(crate::panel_docking::visible(&app, ID));
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        assert!(crate::panel_docking::visible(&app, ID));
    }

    /// The text the latest frames paint once the pointer has rested on `name`, its tooltip included.
    fn tip(panel: &mut Panel, name: &str) -> String {
        panel.hover(name);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        panel.texts().into_iter().map(|(text, _)| text).collect::<Vec<_>>().join("\n")
    }

    /// Whether the footer's Make, Release, Options…, Expand and Convert to Symbol Set buttons are on.
    fn footer(panel: &Panel) -> [bool; 5] {
        ["Make", "Release", "Options…", "Expand", "Convert to Symbol Set"].map(|name| panel.enabled(name))
    }

    /// Whether node `id` of the active document is a Repeater.
    fn is_repeater(app: &VectorcraftApp, id: u64) -> bool {
        let Some(st) = app.session.active() else { return false };
        st.doc.node(vectorcraft_doc::NodeId(id)).is_some_and(
            |n| matches!(&n.kind, vectorcraft_doc::NodeKind::Repeat(spec) if matches!(spec.kind, vectorcraft_doc::RepeatKind::Repeater(_))),
        )
    }

    /// The footer's buttons stay on the panel whatever the selection: Make is on with the shapes and a path for them
    /// to fill selected, off when the only path is a line, and on again once a live effect gives the line a filled
    /// outline. The other buttons are on while the panel shows a Repeater. A dimmed button's tooltip says why.
    #[test]
    fn the_footer_buttons_stay_and_dim_while_they_cannot_run() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        assert_eq!(footer(&panel), [false; 5], "one object is selected");
        let shown = tip(&mut panel, "Make");
        assert!(shown.contains("select the shapes to repeat and the boundary they fill (two or more objects)"), "{shown}");
        let shown = tip(&mut panel, "Release");
        assert!(shown.contains("Select a Repeater."), "{shown}");
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        assert_eq!(footer(&panel), [true, false, false, false, false], "two objects and no Repeater are selected");
        panel.click("Make");
        assert!(selected(&mut panel.app()).is_some(), "Make builds a Repeater");
        panel.frame();
        assert_eq!(footer(&panel), [false, true, true, true, true], "the new Repeater alone is selected");
        let repeater = shown_id(&panel.app()).unwrap();
        let line = panel.app().run("shape.line", json!({"x1": 0, "y1": 120, "x2": 50, "y2": 170})).unwrap()["id"].clone();
        panel.app().run("select.set", json!({ "ids": [repeater, line] })).unwrap();
        panel.frame();
        assert_eq!(footer(&panel), [false, true, true, true, true], "the Repeater and a line are selected");
        panel.app().run("effect.apply", json!({"ids": [line], "effect": "convertToShape.rectangle", "item": null})).unwrap();
        panel.frame();
        assert_eq!(footer(&panel), [true; 5], "the line's live rectangle outline can be filled");
    }

    /// With no document open, all the footer buttons are dimmed and their tooltips give the no-document reason.
    #[test]
    fn the_footer_buttons_give_the_no_document_reason() {
        let app = VectorcraftApp::new(Session::new(), Default::default());
        let mut panel = Panel::new(app, show);
        assert_eq!(footer(&panel), [false; 5]);
        for name in ["Make", "Release"] {
            let shown = tip(&mut panel, name);
            assert!(shown.contains("no document open"), "{shown}");
        }
    }

    /// The footer's buttons other than Make follow whether the panel shows a Repeater, without asking whether their
    /// commands can run.
    #[test]
    fn the_footer_uses_the_shown_repeater_without_checking_repeat_commands() {
        let panel = panel();
        let mut app = panel.app();
        let repeater = shown_id(&app).unwrap();
        for (ids, shown) in [(json!([]), false), (json!([repeater]), true)] {
            app.run("select.set", json!({"ids": ids})).unwrap();
            assert_eq!(selected(&mut app).is_some(), shown);
            crate::menus::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
            assert_eq!(actions_enabled(&mut app, shown).0, [false, shown, shown, shown, shown]);
            let asked = crate::menus::WHY_OFF_ASKED.take();
            for id in ["object.repeat.release", "object.repeat.options", "object.repeat.expand", TO_SYMBOL_SET] {
                assert!(!asked.iter().any(|asked| asked == id), "{id} was checked");
            }
        }
    }

    /// Make is dimmed while the only shape to repeat has no size, a line whose ends meet, as Make Repeater refuses it
    /// though the path to fill is valid.
    #[test]
    fn make_is_dimmed_for_zero_size_source_art() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.line", json!({"x1": 150, "y1": 10, "x2": 150, "y2": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let panel = Panel::new(app, show);
        assert!(!panel.enabled("Make"), "Make is dimmed for zero-size source art");
        assert!(panel.app().run("object.repeater.make", json!({})).is_err(), "Make Repeater refuses the selection");
    }

    /// Make is dimmed with a Repeater's boundary and its shape selected inside it, as Make Repeater refuses to take the
    /// boundary out of that Repeater.
    #[test]
    fn make_is_dimmed_when_wrapping_would_remove_a_repeater_boundary() {
        let mut panel = panel();
        {
            let mut app = panel.app();
            let id = vectorcraft_doc::NodeId(shown_id(&app).unwrap());
            let node = app.session.active().unwrap().doc.node(id).unwrap();
            let vectorcraft_doc::NodeKind::Repeat(spec) = &node.kind else { panic!("expected a Repeater") };
            let shape = spec.source.first().unwrap().id.0;
            let boundary = spec.source.last().unwrap().id.0;
            app.run("select.set", json!({ "ids": [shape, boundary] })).unwrap();
        }
        panel.frame();
        assert!(!panel.enabled("Make"), "Make is dimmed when wrapping would remove the boundary");
        let shown = tip(&mut panel, "Make");
        assert!(shown.contains("release the Repeater before removing its boundary"), "{shown}");
        let reason = panel.app().run("object.repeater.make", json!({})).unwrap_err();
        assert!(reason.contains("release the Repeater before removing its boundary"), "{reason}");
    }

    /// With two Repeaters and no path selected, Make is dimmed, Expand expands the Repeater the panel shows and leaves
    /// the other, and Options… opens Repeater Style.
    #[test]
    fn the_footer_buttons_act_on_the_shown_repeater() {
        let mut panel = panel();
        let first = shown_id(&panel.app()).unwrap();
        panel.app().run("edit.duplicate", json!({"dx": 200})).unwrap();
        let second = shown_id(&panel.app()).unwrap();
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        assert_eq!(footer(&panel), [false, true, true, true, true], "two Repeaters and no path to fill are selected");
        let shown = shown_id(&panel.app()).unwrap();
        let other = if shown == first { second } else { first };
        panel.click("Expand");
        assert!(!is_repeater(&panel.app(), shown), "the shown Repeater is expanded");
        assert!(is_repeater(&panel.app(), other), "the other Repeater stays");
        panel.app().run("select.set", json!({ "ids": [other] })).unwrap();
        panel.frame();
        panel.click("Options…");
        let style = craft::ui::dialog::dialog_id(crate::dialogs::repeater_style::KEY);
        assert!(panel.app().dialogs().unwrap().with(|host| host.open_serial(style).is_some()), "Options… opens Repeater Style");
    }

    /// Convert to Symbol Set in the footer and in the panel menu turns the Repeater the panel shows into a symbol set
    /// and leaves the other selected Repeater. The menu row is dimmed with no Repeater shown.
    #[test]
    fn convert_to_symbol_set_acts_on_the_shown_repeater() {
        for from_menu in [false, true] {
            let mut panel = panel();
            let first = shown_id(&panel.app()).unwrap();
            panel.app().run("edit.duplicate", json!({"dx": 200})).unwrap();
            let second = shown_id(&panel.app()).unwrap();
            panel.app().run("select.all", json!({})).unwrap();
            panel.frame();
            let shown = shown_id(&panel.app()).unwrap();
            let other = if shown == first { second } else { first };
            if from_menu {
                run_row(&mut panel.app(), "Convert to Symbol Set");
            } else {
                panel.click("Convert to Symbol Set");
            }
            let app = panel.app();
            let st = app.session.active().unwrap();
            assert!(!is_repeater(&app, shown) && is_repeater(&app, other), "from_menu {from_menu}: only the shown Repeater is converted");
            let [set] = st.selection.objects[..] else { panic!("from_menu {from_menu}: the set alone is selected") };
            assert!(vectorcraft_engine::cmd::is_symbol_set(st.doc.node(set).unwrap()), "from_menu {from_menu}: a symbol set is selected");
            assert!(!menu_row(&app, "Convert to Symbol Set").1, "from_menu {from_menu}: no Repeater is shown");
        }
    }

    /// The panel menu's row titled `title`, in the menu or one of its submenus, and whether it is on.
    fn menu_row(app: &VectorcraftApp, title: &str) -> (CommandRef, bool) {
        fn find(rows: &[PanelRow], states: &CommandStates, title: &str) -> Option<(CommandRef, bool)> {
            rows.iter().find_map(|row| match row {
                PanelRow::Command(command) => {
                    let state = states.get(command)?;
                    (state.title_ref().map(|t| &**t) == Some(title)).then(|| (command.clone(), state.is_enabled()))
                }
                PanelRow::Labelled(label, command) if label.as_str() == title => {
                    Some((command.clone(), states.get(command).is_none_or(|state| state.is_enabled())))
                }
                PanelRow::Submenu(_, rows) | PanelRow::SubmenuEnabled(_, _, rows) => find(rows, states, title),
                _ => None,
            })
        }
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        find(&menu_rows(app), &states, title).unwrap_or_else(|| panic!("no menu row {title}"))
    }

    /// Runs the panel menu's row titled `title` as the menu does, once it is on.
    fn run_row(app: &mut VectorcraftApp, title: &str) {
        let (command, on) = menu_row(app, title);
        assert!(on, "{title} is dimmed");
        app.run(&command.id, command.params).unwrap_or_else(|e| panic!("{title}: {e}"));
    }

    /// Saves, through the name dialog the row `title` opens, under the name the dialog suggests or under `name`.
    fn save_row(app: &mut VectorcraftApp, title: &str, name: Option<&str>) {
        run_row(app, title);
        let dialog = crate::tests::picks::open_dialogs(app).first().map(|d| d.id).expect("the name dialog");
        let fields: Vec<(&str, Value)> = name.map(|name| ("name", json!(name))).into_iter().collect();
        crate::tests::picks::answer_dialog(app, dialog, &fields, true);
    }

    /// Draws the panel menu in a popup so its submenus can open.
    fn draw_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
        use craft::ui::contract::Trigger;
        use craft::ui::menu::{Menu, PanelMenu};

        let opener = Button::new("Open Repeater menu").show(ui);
        Menu::new("Repeater menu").opened_by(&opener, Trigger::Click).show(ui, |ui, _| {
            PanelMenu::new(menu_rows(app), Vec::new()).show(ui);
        });
    }

    /// A saved style's ampersand appears in its painted label and accessible name, and choosing the row applies it.
    #[test]
    fn a_saved_geometry_style_draws_its_ampersand_and_applies() {
        let name = "Wide & Tall";
        let mut panel = panel_with(draw_menu);
        let space = option(&panel, "spaceX");
        assert!(space.is_number(), "the Repeater has horizontal spacing");
        {
            let mut app = panel.app();
            let id = shown_id(&app).expect("the shown Repeater");
            assert!(app.session.active().unwrap().doc.repeater_styles.is_empty());
            save_row(&mut app, "Save Geometry Style…", Some(name));
            assert!(app.session.active().unwrap().doc.repeater_styles.contains_key(name));
            assert!(crate::tests::picks::open_dialogs(&app).is_empty());
            app.run("object.repeater.options", json!({ "ids": [id], "spaceX": 30 })).unwrap();
            assert_eq!(shown_id(&app), Some(id));
        }
        let changed_space = option(&panel, "spaceX");
        assert_eq!(changed_space.as_f64(), Some(30.0), "the spacing edit took effect");
        assert_ne!(changed_space, space, "the spacing differs from the saved style");
        panel.click("Open Repeater menu");
        assert!(panel.menu_item_enabled("Apply Geometry Style"));
        panel.click_menu_item("Apply Geometry Style");
        panel.frame();
        assert_eq!(panel.painted(name).len(), 1, "the style row draws {name:?}");
        assert!(panel.shows(name), "the style row is named {name:?}");
        assert!(panel.menu_item_enabled(name));
        panel.click_menu_item(name);
        assert_eq!(option(&panel, "spaceX"), space, "the style restores its saved spacing");
    }

    /// The panel menu saves the shown Repeater's geometry as a style and as a preset, applies a saved one as one
    /// undo step, and copies and pastes it. Each Apply submenu is dimmed until geometry is saved in its scope. Paste
    /// waits for a copy, and every row is dimmed with no Repeater shown.
    #[test]
    fn the_panel_menu_saves_applies_copies_and_pastes_geometry() {
        // Apply Geometry Style and Apply Geometry Preset: `Some(true)` when the submenu opens, `Some(false)` when it is
        // dimmed with no rows.
        let applies = |app: &VectorcraftApp| {
            let rows = menu_rows(app);
            [2, 3].map(|at| match &rows[at] {
                PanelRow::Submenu(..) => Some(true),
                PanelRow::SubmenuEnabled(_, false, items) if items.is_empty() => Some(false),
                _ => None,
            })
        };
        let panel = panel();
        let mut app = panel.app();
        let id = shown_id(&app).unwrap();
        let space = selected(&mut app).unwrap()["spaceX"].clone();
        assert!(app.session.active().unwrap().doc.repeater_styles.is_empty(), "the document starts with no geometry styles");
        assert!(app.session.prefs.repeater_presets.is_empty(), "the preferences start with no geometry presets");
        assert_eq!(applies(&app), [Some(false), Some(false)], "both Apply submenus are dimmed with nothing saved");
        assert!(!menu_row(&app, "Paste Geometry").1, "Paste waits for a copy");
        save_row(&mut app, "Save Geometry Style…", None);
        assert!(app.session.active().unwrap().doc.repeater_styles.contains_key("Geometry Style 1"), "the suggested name");
        assert_eq!(applies(&app), [Some(true), Some(false)], "a saved style opens Apply Geometry Style only");
        save_row(&mut app, "Save Geometry Preset…", Some("Kept"));
        assert!(app.session.prefs.repeater_presets.contains_key("Kept"), "the typed name");
        assert_eq!(applies(&app), [Some(true), Some(true)], "a saved preset opens Apply Geometry Preset");

        let mut states = CommandStates::new();
        menu_states(&app, &mut states);
        for title in ["Geometry Style 1", "Kept"] {
            let (command, _) = menu_row(&app, title);
            assert!(states.get(&command).is_none(), "{title} takes its title from its row and has no command state");
        }

        app.run("object.repeater.options", json!({ "ids": [id], "spaceX": 30 })).unwrap();
        let steps = app.session.active().unwrap().history.undo.len();
        run_row(&mut app, "Geometry Style 1");
        assert_eq!(selected(&mut app).unwrap()["spaceX"], space, "the style's spacing comes back");
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1, "one undo step");
        app.run("object.repeater.options", json!({ "ids": [id], "spaceX": 30 })).unwrap();
        run_row(&mut app, "Kept");
        assert_eq!(selected(&mut app).unwrap()["spaceX"], space, "the preset's spacing comes back");

        run_row(&mut app, "Copy Geometry");
        assert!(menu_row(&app, "Paste Geometry").1, "a copy turns Paste on");
        app.run("object.repeater.options", json!({ "ids": [id], "spaceX": 40 })).unwrap();
        run_row(&mut app, "Paste Geometry");
        assert_eq!(selected(&mut app).unwrap()["spaceX"], space, "Paste gives the copied spacing back");

        app.run("select.none", json!({})).unwrap();
        for title in ["Save Geometry Style…", "Save Geometry Preset…", "Copy Geometry", "Paste Geometry"] {
            assert!(!menu_row(&app, title).1, "{title} is dimmed with no Repeater shown");
        }
        let rows = menu_rows(&app);
        assert!(matches!(&rows[2], PanelRow::SubmenuEnabled(_, false, styles) if styles.is_empty()), "Apply Geometry Style is dimmed");
        assert!(app.run(SAVE_STYLE, Value::Null).is_err(), "Save Geometry Style… needs a Repeater");
    }

    /// A save dialog's OK saves nothing once another document is the active one, though that document has a
    /// Repeater with the same id.
    #[test]
    fn a_save_dialog_saves_nothing_once_another_document_is_active() {
        let panel = panel();
        let mut app = panel.app();
        let id = shown_id(&app).unwrap();
        run_row(&mut app, "Save Geometry Style…");
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        assert_eq!(shown_id(&app), Some(id), "the new document's Repeater has the same id");
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("the name dialog");
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(crate::tests::picks::open_dialogs(&app).is_empty(), "OK closes the dialog");
        assert!(app.session.documents().iter().all(|st| st.doc.repeater_styles.is_empty()), "no document has a saved style");
    }

    /// A save dialog saves geometry from the Repeater shown when it opened, even after the selection changes.
    #[test]
    fn a_save_dialog_keeps_the_repeater_shown_when_it_opened() {
        let panel = panel();
        let mut app = panel.app();
        let first = shown_id(&app).unwrap();
        let first_spacing = selected(&mut app).unwrap()["spaceX"].as_f64().unwrap();
        app.run("edit.duplicate", json!({"dx": 200})).unwrap();
        let second = shown_id(&app).unwrap();
        assert_ne!(first, second, "the duplicate is a separate Repeater");
        app.run("object.repeater.options", json!({"ids": [second], "spaceX": 30})).unwrap();
        let second_spacing = selected(&mut app).unwrap()["spaceX"].as_f64().unwrap();
        assert_eq!(second_spacing, 30.0);
        assert_ne!(first_spacing, second_spacing, "the Repeaters have different spacing");

        app.run("select.set", json!({"ids": [first]})).unwrap();
        assert_eq!(shown_id(&app), Some(first));
        assert_eq!(selected(&mut app).unwrap()["spaceX"].as_f64(), Some(first_spacing));
        assert!(app.session.active().unwrap().doc.repeater_styles.is_empty());
        run_row(&mut app, "Save Geometry Style…");
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("the name dialog");
        app.run("select.set", json!({"ids": [second]})).unwrap();
        assert_eq!(shown_id(&app), Some(second));
        crate::tests::picks::answer_dialog(&mut app, dialog, &[("name", json!("Saved spacing"))], true);

        assert!(crate::tests::picks::open_dialogs(&app).is_empty(), "OK closes the dialog");
        let styles = &app.session.active().unwrap().doc.repeater_styles;
        assert_eq!(styles.get("Saved spacing").unwrap().space_x, first_spacing);
    }

    #[test]
    fn a_save_row_keeps_its_target_when_selection_changes_before_dispatch() {
        let panel = panel();
        let mut app = panel.app();
        let first = shown_id(&app).unwrap();
        let first_spacing = selected(&mut app).unwrap()["spaceX"].as_f64().unwrap();
        let (command, enabled) = menu_row(&app, "Save Geometry Style…");
        assert!(enabled);

        app.run("edit.duplicate", json!({"dx": 200})).unwrap();
        let second = shown_id(&app).unwrap();
        assert_ne!(first, second);
        app.run("object.repeater.options", json!({"ids": [second], "spaceX": 30})).unwrap();
        assert_eq!(shown_id(&app), Some(second));
        let second_spacing = selected(&mut app).unwrap()["spaceX"].as_f64().unwrap();
        assert_ne!(first_spacing, second_spacing);
        assert!(app.session.active().unwrap().doc.repeater_styles.is_empty());
        assert!(crate::tests::picks::open_dialogs(&app).is_empty());

        app.run(&command.id, command.params).unwrap();
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("the name dialog");
        crate::tests::picks::answer_dialog(&mut app, dialog, &[("name", json!("Saved spacing"))], true);
        assert!(crate::tests::picks::open_dialogs(&app).is_empty());
        let styles = &app.session.active().unwrap().doc.repeater_styles;
        assert_eq!(styles.get("Saved spacing").unwrap().space_x, first_spacing);
    }

    #[test]
    fn a_save_row_rejects_a_target_that_is_not_a_repeater() {
        let panel = panel();
        let mut app = panel.app();
        let repeater = shown_id(&app).unwrap();
        let other = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        assert!(app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).is_some());
        assert!(!is_repeater(&app, other));
        app.run("select.set", json!({"ids": [repeater]})).unwrap();
        assert_eq!(shown_id(&app), Some(repeater));
        assert!(crate::tests::picks::open_dialogs(&app).is_empty());

        for params in [json!({"id": other}), json!({"id": repeater.to_string()}), json!([other])] {
            assert_eq!(app.run(SAVE_STYLE, params).unwrap_err(), "Select a Repeater.");
            assert!(crate::tests::picks::open_dialogs(&app).is_empty());
        }
    }

    /// A save dialog's OK saves nothing after Undo took its Repeater away and a new Repeater took the same id: the
    /// dialog stays open and asks to be reopened.
    #[test]
    fn a_save_dialog_refuses_to_save_from_a_reused_repeater_id() {
        let panel = panel();
        let mut app = panel.app();
        let id = shown_id(&app).unwrap();
        run_row(&mut app, "Save Geometry Style…");
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("the name dialog");

        app.run("edit.undo", json!({})).unwrap();
        assert!(!is_repeater(&app, id), "Undo removes the original Repeater");
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        assert_eq!(shown_id(&app), Some(id), "the replacement Repeater has the same id");
        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);

        assert!(app.session.active().unwrap().doc.repeater_styles.is_empty(), "OK saves no style from the replacement");
        assert!(crate::tests::picks::open_dialogs(&app).iter().any(|d| d.id == dialog), "the name dialog stays open");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    /// A save dialog opened on a previewed Repeater stays open after the interaction is canceled and a replacement
    /// takes the same ID. OK asks to reopen the dialog and saves no style from the replacement.
    #[test]
    fn a_save_dialog_refuses_to_save_from_a_repeater_id_reused_after_cancel() {
        let panel = panel();
        let mut app = panel.app();
        let original = shown_id(&app).expect("the original Repeater");
        app.run("edit.undo", json!({})).unwrap();
        assert!(!is_repeater(&app, original), "Undo removes the original Repeater");
        app.run("select.all", json!({})).unwrap();
        app.session.begin_interaction("Make Repeater").unwrap();
        let preview = app.session.preview(MAKE, &json!({})).unwrap();
        let id = preview["id"].as_u64().expect("the previewed Repeater's ID");
        assert_eq!(shown_id(&app), Some(id));
        assert!(crate::tests::picks::open_dialogs(&app).is_empty());
        run_row(&mut app, "Save Geometry Style…");
        let dialog = crate::tests::picks::open_dialogs(&app).first().map(|d| d.id).expect("the name dialog");
        assert!(app.session.in_interaction(), "opening the dialog keeps the interaction active");
        assert_eq!(shown_id(&app), Some(id), "opening the dialog keeps the previewed Repeater");
        let st = app.session.active().unwrap();
        let (rollbacks, history_restores) = (st.rollbacks, st.history_restores);

        app.session.cancel_interaction().unwrap();
        assert!(!app.session.in_interaction());
        assert!(!is_repeater(&app, id), "canceling removes the previewed Repeater");
        assert!(app.session.active().unwrap().rollbacks > rollbacks, "canceling advances the rollback count");
        app.run(MAKE, json!({})).unwrap();
        assert_eq!(shown_id(&app), Some(id), "the replacement Repeater has the same ID");
        let st = app.session.active().unwrap();
        assert_eq!(st.history_restores, history_restores, "history was never restored while the dialog was open");
        assert!(st.doc.repeater_styles.is_empty());

        crate::tests::picks::answer_dialog(&mut app, dialog, &[], true);
        assert!(app.session.active().unwrap().doc.repeater_styles.is_empty(), "OK saves no style from the replacement");
        assert!(crate::tests::picks::open_dialogs(&app).iter().any(|d| d.id == dialog), "the name dialog stays open");
        assert!(matches!(
            app.dialogs().unwrap().with(|h| h.held_state(dialog)),
            Some(craft::ui::dialog::HeldOk::Refused(reason)) if reason.as_str().contains("Reopen this dialog after Undo, Redo or a canceled edit")
        ));
    }

    #[test]
    fn repeater_review_info_cache_tracks_selection_revision_and_previews() {
        let panel = panel();
        let mut app = panel.app();
        let before = selected(&mut app).unwrap();
        assert!(app.canvas.repeater_info.is_some());
        let reads = SELECTED_READS.with(|n| n.get());
        assert_eq!(selected(&mut app), Some(before.clone()));
        SELECTED_READS.with(|n| assert_eq!(n.get(), reads));
        let id = vectorcraft_doc::NodeId(before["id"].as_u64().unwrap());
        app.session.active_mut().unwrap().selection.target = Some(id);
        assert_eq!(selected(&mut app), Some(before.clone()));
        SELECTED_READS.with(|n| assert!(n.get() > reads, "selection metadata invalidates the cache"));
        app.session.begin_interaction("spacing").unwrap();
        app.session.preview("object.repeater.options", &json!({"spaceX":200,"spaceY":200})).unwrap();
        assert_ne!(selected(&mut app).unwrap()["copies"], before["copies"]);
        assert!(app.canvas.repeater_info.is_none());
        app.session.cancel_interaction().unwrap();
        assert_eq!(selected(&mut app), Some(before));
        app.run("select.none", json!({})).unwrap();
        assert!(selected(&mut app).is_none());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        assert!(selected(&mut app).is_none());
    }

    /// The footer's Make check runs once while the document and the selection stay as they are and again after either
    /// changes. During an interaction it does not run, and the value kept before it stands. The first draw after the
    /// interaction is canceled checks at most once.
    #[test]
    fn make_eligibility_cache_tracks_selection_and_revision() {
        let _steady = vectorcraft_plugins::steady::steady_plugins();
        let reads = MAKE_READS.with(|n| n.get());
        let mut panel = panel();
        panel.frame();
        panel.frame();
        MAKE_READS.with(|n| assert_eq!(n.get(), reads + 1, "unchanged draws share one check"));

        let id = shown_id(&panel.app()).unwrap();
        panel.app().session.active_mut().unwrap().selection.target = Some(vectorcraft_doc::NodeId(id));
        panel.frame();
        MAKE_READS.with(|n| assert_eq!(n.get(), reads + 2, "selection metadata invalidates the cache"));

        panel.app().run("object.repeater.options", json!({"spaceX": 200})).unwrap();
        panel.frame();
        MAKE_READS.with(|n| assert_eq!(n.get(), reads + 3, "a document edit invalidates the cache"));

        let cached = panel.app().canvas.repeater_make.clone();
        let make_enabled = panel.enabled("Make");
        panel.app().session.begin_interaction("spacing").unwrap();
        panel.app().session.preview("object.repeater.options", &json!({"spaceX": 300})).unwrap();
        panel.frame();
        panel.frame();
        MAKE_READS.with(|n| assert_eq!(n.get(), reads + 3, "preview draws run no Make checks"));
        assert_eq!(panel.app().canvas.repeater_make, cached, "an interaction keeps the previous cache entry");
        assert_eq!(panel.enabled("Make"), make_enabled, "the Make state stays the same during an interaction");
        panel.app().session.cancel_interaction().unwrap();
        panel.frame();
        MAKE_READS.with(|n| assert!(n.get() <= reads + 4, "the first draw after canceling checks at most once"));
    }

    #[test]
    fn make_eligibility_cache_tracks_the_plugin_revision() {
        use vectorcraft_plugins::{registry, steady::steady_plugins, wat as tpl};
        use vectorcraft_render::effects::plugin_revision;

        let _steady = steady_plugins();
        let plugin = "test.ui.repeater.make";
        assert!(registry::get(plugin).is_none());
        let revision = plugin_revision();
        let mut panel = panel();
        let document_key = |app: &VectorcraftApp| {
            let st = app.session.active().unwrap();
            (st.uid, st.revision, st.selection.clone())
        };
        let key = document_key(&panel.app());
        assert!(panel.app().canvas.repeater_make.is_some());
        assert!(!panel.app().session.in_interaction());
        let reads = MAKE_READS.with(|n| n.get());

        let effect = tpl::module(&tpl::manifest(plugin, "effect", "{}"), tpl::ECHO, "", 1);
        registry::install_bytes(&wat::parse_str(effect).unwrap()).unwrap();
        let installed_revision = plugin_revision();
        panel.frame();
        let first_frame_reads = MAKE_READS.with(|n| n.get());
        panel.frame();
        let second_frame_reads = MAKE_READS.with(|n| n.get());
        assert!(registry::remove(plugin));

        assert_ne!(installed_revision, revision);
        assert_eq!(document_key(&panel.app()), key);
        assert_eq!(first_frame_reads, reads + 1, "the plug-in revision invalidates the cache");
        assert_eq!(second_frame_reads, first_frame_reads, "the next frame reuses the new check");
    }

    /// Two documents with the same revision and selection keep separate Make results, even during an interaction.
    #[test]
    fn make_eligibility_cache_tracks_the_active_document() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        for (x2, y2) in [(170, 20), (150, 10)] {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
            app.run("shape.line", json!({"x1": 150, "y1": 10, "x2": x2, "y2": y2})).unwrap();
            app.run("select.all", json!({})).unwrap();
        }
        assert!(app.session.set_active(0));
        let st = app.session.active().unwrap();
        let (uid, revision, selection) = (st.uid, st.revision, st.selection.clone());
        let mut panel = Panel::new(app, show);
        assert!(panel.enabled("Make"), "Make is enabled in the first document");

        {
            let mut app = panel.app();
            assert!(app.session.set_active(1));
            let st = app.session.active().unwrap();
            assert_ne!(st.uid, uid);
            assert_eq!(st.revision, revision);
            assert_eq!(st.selection, selection);
        }
        panel.frame();
        assert!(!panel.enabled("Make"), "Make is dimmed in the second document");

        assert!(panel.app().session.set_active(0));
        panel.frame();
        assert!(panel.enabled("Make"), "Make is on again in the first document");
        {
            let mut app = panel.app();
            assert!(app.session.set_active(1));
            app.session.begin_interaction("Move").unwrap();
        }
        panel.frame();
        assert!(panel.app().session.in_interaction());
        assert!(!panel.enabled("Make"), "An interaction in the second document does not reuse the first document's result");
        assert!(make_eligible(&mut panel.app()).is_none(), "the active document has no cached Make result");
        assert!(tip(&mut panel, "Make").contains("Finish the active edit first."));
    }

    /// With Start New Repeaters From the Last Settings on, Make follows the settings the make would start from: a
    /// change to the last Repeater in another document dims it, and turning the preference off enables it again.
    #[test]
    fn make_eligibility_cache_tracks_the_last_settings() {
        let _steady = vectorcraft_plugins::steady::steady_plugins();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        for (boundary, side) in [(1000, 10), (50, 5)] {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": boundary, "height": boundary})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": side, "height": side})).unwrap();
            app.run("select.all", json!({})).unwrap();
        }
        app.run("object.repeater.make", json!({})).unwrap();
        app.run("prefs.set", json!({"key": "repeaterLastSettings", "value": true})).unwrap();
        assert!(app.session.set_active(0));
        let mut panel = Panel::new(app, show);
        assert!(panel.enabled("Make"), "the last Repeater's Grid settings fit the selection");

        {
            let mut app = panel.app();
            assert!(app.session.set_active(1));
            // 1 pt tiles fit the 50 pt boundary, and are over the tile limit in the 1000 pt one.
            app.run("object.repeater.options", json!({"geometry": "recursion", "recursionOptions": {"minSize": 1}})).unwrap();
            assert!(app.session.set_active(0));
        }
        panel.frame();
        assert!(!panel.enabled("Make"), "the last Repeater's Recursion settings do not");
        let reads = MAKE_READS.with(|n| n.get());
        panel.frame();
        MAKE_READS.with(|n| assert_eq!(n.get(), reads, "unchanged draws share one check"));
        assert!(panel.app().run("object.repeater.make", json!({})).is_err(), "Make Repeater refuses the selection");

        panel.app().run("prefs.set", json!({"key": "repeaterLastSettings", "value": false})).unwrap();
        panel.frame();
        assert!(panel.enabled("Make"), "the default settings fit the selection");
    }

    #[test]
    fn a_field_sets_the_selected_repeaters_option_as_one_undo_step() {
        let mut panel = panel();
        panel.frame();
        panel.type_into("Space X", "4");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
        panel.type_into("Shift X", "50");
        assert_eq!(option(&panel, "shiftX"), json!(50.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "shiftX"), json!(0.0), "one step undoes the shift alone");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
    }

    #[test]
    fn the_hex_grid_sets_the_spacing_until_a_space_is_edited() {
        let mut panel = panel();
        panel.frame();
        assert!(!panel.shows("Gap"));
        panel.click("Hex Grid");
        panel.click("Automatic");
        assert_eq!(option(&panel, "hexGrid"), json!("auto"));
        // The source is wider than it is tall, so its hexagons line up in columns.
        assert_eq!((option(&panel, "shiftX"), option(&panel, "shiftY")), (json!(0.0), json!(50.0)));
        panel.type_into("Gap", "2");
        assert_eq!((option(&panel, "hexGap"), option(&panel, "spaceY")), (json!(2.0), json!(2.0)));
        // One extent alone keeps the source's proportions.
        panel.app().session.prefs.constrain_proportions = false;
        panel.type_into("Extent W", "40");
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!(option(&panel, "hexGrid"), json!("auto"));
        panel.type_into("Space X", "4");
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "spaceX")), (json!("none"), json!(4.0)));
        assert_eq!(option(&panel, "shiftY"), json!(50.0), "the rest of the spacing stays");
        assert!(!panel.shows("Gap"));
    }

    /// Artwork edited after the hex grid was set has other proportions than the cell, and the typed extent holds.
    #[test]
    fn a_linked_extent_in_a_hex_grid_keeps_the_typed_length() {
        let mut panel = panel();
        {
            let mut app = panel.app();
            app.session.prefs.constrain_proportions = true;
            app.run("object.repeater.options", json!({ "hexGrid": "auto" })).unwrap();
            let id = NodeId(selected(&mut app).unwrap()["id"].as_u64().unwrap());
            let tall = app.run("shape.rectangle", json!({"x": 150, "y": 50, "width": 10, "height": 20})).unwrap();
            let tall = NodeId(tall["id"].as_u64().unwrap());
            let kind = app.session.active().unwrap().doc.node(tall).unwrap().kind.clone();
            app.session
                .edit("Edit Artwork", |doc, _| {
                    let NodeKind::Repeat(spec) = &mut doc.node_mut(id).unwrap().kind else { panic!("a Repeater") };
                    std::sync::Arc::make_mut(&mut spec.source[0]).kind = kind;
                    Ok(())
                })
                .unwrap();
            app.run("select.set", json!({ "ids": [id.0] })).unwrap();
        }
        panel.frame();
        panel.type_into("Extent W", "40");
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(80.0)));
    }

    #[test]
    fn linked_extents_keep_a_non_square_sources_proportions_and_undo_together() {
        let mut panel = panel();
        panel.app().session.prefs.constrain_proportions = true;
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        let w = option(&panel, "extentW").as_f64().unwrap();
        let h = option(&panel, "extentH").as_f64().unwrap();
        panel.type_into("Extent W", "40");
        let new_w = option(&panel, "extentW").as_f64().unwrap();
        let new_h = option(&panel, "extentH").as_f64().unwrap();
        assert!(new_w > w && new_h > h);
        assert!((new_h / new_w - h / w).abs() < 1e-9);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "extentW"), json!(w));
        assert_eq!(option(&panel, "extentH"), json!(h));
    }

    #[test]
    fn the_flip_buttons_and_check_boxes_toggle_their_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Flip Alternate Columns Vertically");
        assert_eq!(option(&panel, "flipColumnsVertical"), json!(true));
        assert_eq!(option(&panel, "flipRowsHorizontal"), json!(false));
        panel.click("Clipped Content");
        assert_eq!(option(&panel, "clipped"), json!(false));
    }

    /// The grid of the selected Repeater.
    fn grid(panel: &Panel) -> vectorcraft_doc::repeater::RepeaterGrid {
        let app = panel.app();
        let st = app.session.active().unwrap();
        let grid = st.selection.objects.iter().find_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
            Some(vectorcraft_doc::NodeKind::Repeat(spec)) => match &spec.kind {
                vectorcraft_doc::RepeatKind::Repeater(grid) => Some((**grid).clone()),
                _ => None,
            },
            _ => None,
        });
        grid.unwrap()
    }

    /// What the selected Repeater's flip does to its copies on the page, read from the layout:
    /// whether the mirrored copies make up every other row of the page rather than every other
    /// column, read from the nearest mirrored and kept copies and meaningful only while Shift X and
    /// Shift Y leave those lines straight; whether they mirror nearer left to right than top to
    /// bottom; and whether the mirror is tilted off the page's axes.
    fn page_flip(panel: &Panel) -> (bool, bool, bool) {
        use craft_geom::{Affine, FillRule, Rect, shapes};
        use vectorcraft_doc::repeater::repeater_transforms;
        let source = Rect::new(0.0, 0.0, 20.0, 10.0);
        let grid = vectorcraft_doc::repeater::RepeaterGrid { clipped: false, ..grid(panel) };
        let boundary = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
        let copies = repeater_transforms(&grid, source, &boundary, FillRule::NonZero);
        let (mirrored, kept): (Vec<_>, Vec<_>) = copies.iter().partition(|m| m.determinant() < 0.0);
        assert!(!mirrored.is_empty() && !kept.is_empty(), "the flip mirrors some copies and keeps the others");
        // A mirror along the page's axes keeps x and y apart: its matrix has no `b` term.
        let look = |m: &Affine| {
            let [a, b, ..] = m.as_coeffs();
            (a < 0.0, b.abs() > 1e-9)
        };
        let (left_right, tilted) = look(mirrored[0]);
        assert!(mirrored.iter().all(|&m| look(m) == (left_right, tilted)), "every mirrored copy mirrors the same way");
        // Each transform takes the document point that the grid's source frame measures as the
        // source's center to the middle of the copy's cell. The nearest mirrored and kept copies are
        // in neighboring rows (or columns) of the grid, so the step between them runs nearer up and
        // down the page when the mirrored copies make up page rows.
        let middle = grid.source_frame().inverse() * source.center();
        let step = mirrored
            .iter()
            .flat_map(|m| kept.iter().map(move |k| **k * middle - **m * middle))
            .min_by(|a, b| a.hypot2().total_cmp(&b.hypot2()))
            .unwrap();
        (step.y.abs() > step.x.abs(), left_right, tilted)
    }

    /// On a grid without Shift X or Shift Y, each flip button's icon shows how its mirrored lines
    /// lie on the page, as read from the layout. Its description names the grid rows or columns it
    /// flips and the page direction of the mirror, with "tilted with the grid" when the angle is off
    /// the page axes.
    #[test]
    fn each_flip_button_shows_the_mirror_its_copies_make() {
        // The icons are keyed by whether the lines are page rows and whether the mirror is left to right.
        let icons = [
            ((true, true), "dc-flip-rows-left-right"),
            ((true, false), "dc-flip-rows-top-bottom"),
            ((false, true), "dc-flip-columns-left-right"),
            ((false, false), "dc-flip-columns-top-bottom"),
        ];
        // The descriptions are keyed by whether the button flips grid rows and whether the mirror is left to right.
        let descriptions = [
            ((true, true), "Mirror every other grid row left to right", "Mirror every other grid row left to right, tilted with the grid"),
            ((true, false), "Mirror every other grid row top to bottom", "Mirror every other grid row top to bottom, tilted with the grid"),
            ((false, true), "Mirror every other grid column left to right", "Mirror every other grid column left to right, tilted with the grid"),
            ((false, false), "Mirror every other grid column top to bottom", "Mirror every other grid column top to bottom, tilted with the grid"),
        ];
        for angle in [0.0, 30.0, 90.0, -60.0] {
            for (key, label, ..) in FLIPS {
                let mut panel = panel();
                panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
                panel.frame();
                panel.click(label);
                assert_eq!(option(&panel, key), json!(true), "{label} at {angle}°");
                let (rows, left_right, tilted) = page_flip(&panel);
                let (_, icon) = icons.iter().find(|(look, _)| *look == (rows, left_right)).unwrap();
                SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
                panel.frame();
                let shown = SHOWN_FLIP_ICONS.with(|shown| shown.borrow().clone());
                assert!(shown.contains(&(key, *icon)), "{label} at {angle}° mirrors rows {rows}, left to right {left_right}, but shows {shown:?}");
                let grid_rows = label.contains("Rows");
                let (_, on_axes, off_axes) = descriptions.iter().find(|(look, ..)| *look == (grid_rows, left_right)).unwrap();
                let description = if tilted { off_axes } else { on_axes };
                assert_eq!(panel.description(label).as_deref(), Some(*description), "{label} at {angle}°");
            }
        }
    }

    /// Typing a quarter turn into Angle swaps the icons in the open panel. The description of
    /// a horizontal row flip still names grid rows and now says the mirror is top to bottom.
    #[test]
    fn the_flip_icons_follow_an_angle_typed_into_the_panel() {
        let mut panel = panel();
        SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
        panel.frame();
        SHOWN_FLIP_ICONS.with(|shown| {
            let shown = shown.borrow();
            assert!(shown.contains(&("flipRowsHorizontal", "dc-flip-rows-left-right")));
            assert!(shown.contains(&("flipColumnsHorizontal", "dc-flip-columns-left-right")));
            assert!(shown.contains(&("flipRowsVertical", "dc-flip-rows-top-bottom")));
            assert!(shown.contains(&("flipColumnsVertical", "dc-flip-columns-top-bottom")));
        });
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));

        panel.type_into("Angle", "90");
        assert_eq!(option(&panel, "angle"), json!(90.0));
        SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
        panel.frame();
        SHOWN_FLIP_ICONS.with(|shown| {
            let shown = shown.borrow();
            assert!(shown.contains(&("flipRowsHorizontal", "dc-flip-columns-top-bottom")));
            assert!(shown.contains(&("flipColumnsHorizontal", "dc-flip-rows-top-bottom")));
            assert!(shown.contains(&("flipRowsVertical", "dc-flip-columns-left-right")));
            assert!(shown.contains(&("flipColumnsVertical", "dc-flip-rows-left-right")));
        });
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row top to bottom"));
    }

    /// The row flip description names grid rows even when Shift Y staggers the copies.
    #[test]
    fn the_row_flip_description_names_grid_rows_when_shift_y_staggers_copies() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "shiftY": 50 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// Shift Y can stagger the grid rows, and Shift X can stagger the grid columns. A flip of
    /// staggered lines shows only the page direction of its mirror, and the other two buttons keep
    /// their band icons. A shift that is a whole multiple of 200% keeps all four band icons.
    /// The test also covers a quarter-turned grid, whose direction icons swap with the page axes.
    #[test]
    fn staggered_flips_show_only_the_page_direction_of_their_mirror() {
        for (shift_key, shift, angle, kinds) in [
            ("shiftY", 100.0, 0.0, [None, None, Some("dc-flip-columns"), Some("dc-flip-columns")]),
            ("shiftX", 50.0, 0.0, [Some("dc-flip-rows"), Some("dc-flip-rows"), None, None]),
            ("shiftY", 200.0, 0.0, [Some("dc-flip-rows"), Some("dc-flip-rows"), Some("dc-flip-columns"), Some("dc-flip-columns")]),
            ("shiftY", 100.0, 90.0, [None, None, Some("dc-flip-rows"), Some("dc-flip-rows")]),
        ] {
            for ((key, label, ..), kind) in FLIPS.into_iter().zip(kinds) {
                let mut panel = panel();
                panel.app().run("object.repeater.options", json!({ shift_key: shift, "angle": angle })).unwrap();
                panel.frame();
                panel.click(label);
                let (_, left_right, _) = page_flip(&panel);
                SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
                panel.frame();
                let expected = match (kind, left_right) {
                    (None, true) => "flip-vertical-2".to_owned(),
                    (None, false) => "flip-horizontal-2".to_owned(),
                    (Some(band), true) => format!("{band}-left-right"),
                    (Some(band), false) => format!("{band}-top-bottom"),
                };
                SHOWN_FLIP_ICONS.with(|shown| {
                    let shown = shown.borrow();
                    assert!(
                        shown.contains(&(key, expected.as_str())),
                        "{label} with {shift_key} at {shift}% and Angle {angle} should show {expected}, but shows {shown:?}"
                    );
                });
            }
        }
    }

    /// Rotating a Repeater can leave its Angle a rounding residual away from a quarter turn
    /// (`RepeaterGrid::transform` measures the angle again with `atan2`). Such an angle keeps the
    /// flip descriptions on the page's axes.
    #[test]
    fn a_rounding_residual_in_the_angle_keeps_the_flip_descriptions_on_the_page_axes() {
        let mut panel = panel();
        for angle in [-1.4e-14, 180.0 - 3e-14] {
            panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
            panel.frame();
            assert_eq!(
                panel.description("Flip Alternate Rows Horizontally").as_deref(),
                Some("Mirror every other grid row left to right"),
                "at {angle}°"
            );
        }
    }

    /// The layout turns the grid by a whole number of quarter turns exactly, however large the angle
    /// is, so the flip description keeps to the page's axes and gives the direction the copies mirror.
    #[test]
    fn a_huge_multiple_of_a_quarter_turn_keeps_the_flip_descriptions_on_the_page_axes() {
        for (angle, expected) in [
            (90.0 * 2f64.powi(54), "Mirror every other grid row left to right"),
            (90.0 * (2f64.powi(40) + 1.0), "Mirror every other grid row top to bottom"),
        ] {
            let mut panel = panel();
            panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
            panel.frame();
            panel.click("Flip Alternate Rows Horizontally");
            let (_, left_right, tilted) = page_flip(&panel);
            assert!(!tilted, "the layout keeps the grid on the page's axes at {angle}°");
            assert_eq!(left_right, expected.ends_with("left to right"), "the direction the copies mirror at {angle}°");
            panel.frame();
            assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some(expected), "at {angle}°");
        }
    }

    /// A huge angle that is no multiple of 90 degrees turns the grid off the page's axes. The flip
    /// description then says "tilted with the grid".
    #[test]
    fn a_huge_angle_that_turns_the_grid_off_the_page_axes_is_described_as_tilted() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "angle": (90.0 * 2f64.powi(54)).next_up() })).unwrap();
        panel.frame();
        panel.click("Flip Alternate Rows Horizontally");
        let (_, left_right, tilted) = page_flip(&panel);
        assert!(tilted, "the layout turns the grid off the page's axes");
        panel.frame();
        let expected = if left_right {
            "Mirror every other grid row left to right, tilted with the grid"
        } else {
            "Mirror every other grid row top to bottom, tilted with the grid"
        };
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some(expected));
    }

    /// A flip description explains how mirrors combine when another flip button is on.
    #[test]
    fn the_flip_descriptions_say_how_mirrors_combine() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "flipColumnsHorizontal": true })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Where two flips mirror the same copy, two mirrors the same way cancel, and a mirror each way turns it halfway around."
            )
        );
        assert_eq!(panel.description("Flip Alternate Columns Horizontally").as_deref(), Some("Mirror every other grid column left to right"));

        panel.app().run("object.repeater.options", json!({ "flipColumnsHorizontal": false })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// With Rotate by Tone on and a Tone Rotation other than 0, the copies turn after their flips by an
    /// angle set by the darkness of the backdrop under each one, so the flip descriptions add a
    /// sentence that says so. A Tone Rotation of 0, or Rotate by Tone off, leaves the descriptions as
    /// they are.
    #[test]
    fn the_flip_descriptions_say_when_rotate_by_tone_turns_the_copies() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "rotateByTone": true, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Rotate by Tone then turns each copy by an angle set by the darkness of the backdrop under it."
            )
        );

        panel.app().run("object.repeater.options", json!({ "toneRotation": 0 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));

        panel.app().run("object.repeater.options", json!({ "rotateByTone": false, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// With Distorted on, any visible object-level geometry effects of the boundary apply to the
    /// copies after their flips, so the flip descriptions add a sentence that says so, after the
    /// Rotate by Tone sentence when there is one. Turning Distorted off removes the sentence.
    #[test]
    fn the_flip_descriptions_say_when_distorted_applies_boundary_effects() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "distorted": true })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Distorted then applies any visible object-level geometry effects of the boundary to the copies as a group."
            )
        );

        panel.app().run("object.repeater.options", json!({ "rotateByTone": true, "toneRotation": 45 })).unwrap();
        panel.frame();
        assert_eq!(
            panel.description("Flip Alternate Rows Horizontally").as_deref(),
            Some(
                "Mirror every other grid row left to right\n\
                 Rotate by Tone then turns each copy by an angle set by the darkness of the backdrop under it.\n\
                 Distorted then applies any visible object-level geometry effects of the boundary to the copies as a group."
            )
        );

        panel.app().run("object.repeater.options", json!({ "distorted": false, "rotateByTone": false })).unwrap();
        panel.frame();
        assert_eq!(panel.description("Flip Alternate Rows Horizontally").as_deref(), Some("Mirror every other grid row left to right"));
    }

    /// A rest on a flip button shows a tooltip that names the button and says which way it mirrors.
    /// The tooltip follows the grid's Angle.
    #[test]
    fn a_flip_buttons_tooltip_names_it_and_says_which_way_it_mirrors() {
        let mut panel = panel();
        panel.frame();
        let painted = |panel: &Panel, text: &str| panel.texts().iter().any(|(shown, _)| shown.contains(text));
        for (label, direction) in [
            ("Flip Alternate Rows Horizontally", "Mirror every other grid row left to right"),
            ("Flip Alternate Rows Vertically", "Mirror every other grid row top to bottom"),
            ("Flip Alternate Columns Horizontally", "Mirror every other grid column left to right"),
            ("Flip Alternate Columns Vertically", "Mirror every other grid column top to bottom"),
        ] {
            assert!(!painted(&panel, direction), "{label}: no tooltip says {direction} before the rest");
            panel.hover(label);
            panel.advance(2.0);
            panel.frame();
            panel.frame();
            assert!(painted(&panel, label) && painted(&panel, direction), "{label}: the tooltip names it and says {direction}");
        }

        panel.app().run("object.repeater.options", json!({ "angle": 90.0 })).unwrap();
        panel.frame();
        let label = "Flip Alternate Rows Horizontally";
        let direction = "Mirror every other grid row top to bottom";
        assert!(!painted(&panel, direction), "{label}: no tooltip says {direction} before the rest");
        panel.hover(label);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        assert!(painted(&panel, label) && painted(&panel, direction), "{label}: the tooltip names it and says {direction}");
    }

    #[test]
    fn geometry_select_shows_properties_of_the_selected_path_layout() {
        let mut panel = panel();
        panel.frame();
        panel.click("Geometry");
        panel.click("Offset Path");
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        panel.type_into("Spacing", "8");
        assert_eq!(option(&panel, "pathOptions")["spacing"], json!(8.0));
        panel.click("Rotate by Path");
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(true));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(false));
    }

    #[test]
    fn fixed_segment_gap_raises_a_zero_gap_in_the_same_undo_step() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "waves", "pathOptions": {"gap": 0}})).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(MIN_FIXED_SEGMENT_GAP)));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(false), json!(0.0)));

        // A positive gap stays as it is.
        panel.app().run("object.repeater.options", json!({"pathOptions": {"gap": 7}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(7.0)));
    }

    #[test]
    fn automatic_segments_raise_a_zero_fixed_segment_gap() {
        let mut panel = panel();
        let fixed = json!({"geometry": "waves", "pathOptions": {"fixedSegments": 4, "fixedSegmentGap": true, "gap": 0}});
        panel.app().run("object.repeater.options", fixed).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.type_into("Fixed Segments (0 = Auto)", "0");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegments"].clone(), path["gap"].clone()), (json!(0), json!(MIN_FIXED_SEGMENT_GAP)));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }

    #[test]
    fn a_radial_fixed_segment_gap_keeps_a_zero_path_gap() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "concentric", "pathOptions": {"gap": 0}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(0.0)));
    }

    #[test]
    fn switching_to_waves_raises_a_zero_gap_left_by_a_radial_fixed_gap() {
        let mut panel = panel();
        let radial = json!({"geometry": "concentric", "pathOptions": {"gap": 0, "fixedSegmentGap": true}});
        panel.app().run("object.repeater.options", radial).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.click("Geometry");
        panel.click("Waves");
        assert_eq!(option(&panel, "geometry"), json!("waves"));
        assert_eq!(option(&panel, "pathOptions")["gap"], json!(MIN_FIXED_SEGMENT_GAP));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
    }

    #[test]
    fn the_backdrop_pickers_and_fields_edit_the_repeaters_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Scaling");
        panel.click("Backdrop Content");
        assert_eq!(option(&panel, "scaling"), json!("backdropContent"));
        panel.type_into("Scale Min", "32");
        assert_eq!(option(&panel, "scaleMin"), json!(32.0));
        panel.click("Rotate by Tone");
        panel.type_into("Tone Rotation", "90");
        assert_eq!(option(&panel, "toneRotation"), json!(90.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "toneRotation"), json!(45.0));
        assert_eq!(option(&panel, "rotateByTone"), json!(true));
    }

    /// The Repeater's own `resizeChangesCount`, set to `choice` when the caller gives one.
    fn resize_choice(panel: &Panel, choice: Option<Option<bool>>) -> Option<bool> {
        let mut app = panel.app();
        let id = NodeId(shown_id(&app).unwrap());
        if let Some(choice) = choice {
            app.session
                .edit("Older file", |doc, _| {
                    let Some(NodeKind::Repeat(spec)) = doc.node_mut(id).map(|node| &mut node.kind) else { panic!("a Repeat") };
                    let vectorcraft_doc::RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
                    grid.resize_changes_count = choice;
                    Ok(())
                })
                .unwrap();
        }
        let NodeKind::Repeat(spec) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("a Repeat") };
        let vectorcraft_doc::RepeatKind::Repeater(grid) = &spec.kind else { panic!("a Repeater") };
        grid.resize_changes_count
    }

    /// Resize Changes Copy Count sets the Repeater's own option in one undo step and leaves the preference alone.
    #[test]
    fn resize_changes_copy_count_is_the_repeaters_own_option() {
        let mut panel = panel();
        panel.frame();
        assert_eq!(resize_choice(&panel, None), Some(false));
        let steps = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();
        let before = steps(&panel);
        panel.click_role(RESIZE_COUNT, Role::CHECK_BOX);
        assert_eq!((resize_choice(&panel, None), steps(&panel)), (Some(true), before + 1));
        assert!(!panel.app().session.prefs.repeater_resize_changes_count);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(resize_choice(&panel, None), Some(false));
    }

    /// With no Repeater selected, Resize Changes Copy Count sets what new Repeaters start with, and a Repeater made
    /// before keeps its own option.
    #[test]
    fn with_no_repeater_selected_the_resize_option_is_for_new_ones() {
        let mut panel = panel();
        let id = shown_id(&panel.app()).unwrap();
        panel.app().run("select.none", json!({})).unwrap();
        panel.frame();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.click_role(RESIZE_COUNT, Role::CHECK_BOX);
        assert!(panel.app().session.prefs.repeater_resize_changes_count);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps, "a preference is no undo step");
        panel.app().run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(resize_choice(&panel, None), Some(false));
    }

    /// A Repeater from an older file shows the preference, also right after the preference changes, until a click gives
    /// it an option of its own.
    #[test]
    fn a_repeater_without_the_resize_option_shows_the_preference() {
        let mut panel = panel();
        resize_choice(&panel, Some(None));
        for on in [true, false, true] {
            panel.app().run("prefs.set", json!({"key": "repeaterResizeChangesCount", "value": on})).unwrap();
            assert_eq!(option(&panel, "resizeChangesCount"), json!(on));
        }
        panel.frame();
        panel.click_role(RESIZE_COUNT, Role::CHECK_BOX);
        assert_eq!(resize_choice(&panel, None), Some(false), "the click turned the shown option off");
    }

    /// Shows the panel twice and gives the rects of `controls`, each a name and a role.
    fn rects(panel: &mut Panel, controls: &[(&'static str, Role)]) -> Vec<(&'static str, egui::Rect)> {
        panel.frame();
        panel.frame();
        controls.iter().map(|&(name, role)| (name, panel.rect_role(name, role))).collect()
    }

    /// An option that another option of the same geometry turns off keeps its row, dimmed: turning it on or off moves
    /// no control of the panel (#13885).
    #[test]
    fn turning_an_option_on_keeps_every_row_in_place() {
        let field = Role::SPIN_BUTTON;
        let check = Role::CHECK_BOX;
        for (start, change, off_before, off_after, off_stays) in [
            (json!({}), json!({"rotateByTone": true}), vec![("Tone Rotation", field)], vec![], vec![]),
            (json!({}), json!({"scaling": "backdropContent"}), vec![("Scale Min", field), ("Scale Max", field)], vec![], vec![]),
            (
                json!({"geometry": "offsetPath"}),
                json!({"pathOptions": {"mode": "nodes"}}),
                vec![],
                vec![("Shift", field), ("Spacing", field), ("Fixed Count (0 = Auto)", field)],
                vec![],
            ),
            (json!({"geometry": "offsetPath"}), json!({"pathOptions": {"fixedCount": 5}}), vec![], vec![("Spacing", field)], vec![]),
            (
                json!({"geometry": "alongPath"}),
                json!({"pathOptions": {"shape": "ellipse"}}),
                vec![("Scaled Path", check), ("Proportional Scaling", check), ("Rotation", field)],
                vec![],
                vec![],
            ),
            (
                json!({"geometry": "alongPath", "pathOptions": {"shape": "default"}}),
                json!({"pathOptions": {"shape": "line"}}),
                vec![("Scaled Path", check), ("Rotation", field)],
                vec![],
                vec![("Proportional Scaling", check)],
            ),
            (json!({"geometry": "polygonalSpiral"}), json!({"radialOptions": {"sideShape": "curved"}}), vec![("Bending", field)], vec![], vec![]),
        ] {
            let mut panel = panel();
            panel.app().run("object.repeater.options", start).unwrap();
            // Tone Rotation's field starts where the label column ends, and Release is below every row.
            let mut controls = vec![("Clipped Content", check), ("Rotate by Tone", check), ("Tone Rotation", field), ("Release", Role::BUTTON)];
            controls.extend(off_before.iter().chain(&off_after).chain(&off_stays).filter(|(name, _)| *name != "Tone Rotation"));
            let before = rects(&mut panel, &controls);
            let enabled = |panel: &Panel, options: &[(&str, Role)], on: bool| {
                for &(name, role) in options {
                    assert_eq!(panel.enabled_role(name, role), on, "{change}: {name}");
                }
            };
            let try_dimmed = |panel: &mut Panel, options: &[(&str, Role)]| {
                for &(name, role) in options {
                    let info = panel.app().session.execute("object.repeater.info", &json!({})).unwrap();
                    let steps = panel.app().session.active().unwrap().history.undo.len();
                    if role == field {
                        panel.type_into(name, "17");
                    } else {
                        panel.click_role(name, check);
                    }
                    assert_eq!(panel.app().session.execute("object.repeater.info", &json!({})).unwrap(), info, "{change}: {name}");
                    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps, "{change}: {name}");
                }
            };
            enabled(&panel, &off_before, false);
            enabled(&panel, &off_after, true);
            enabled(&panel, &off_stays, false);
            try_dimmed(&mut panel, &off_before);
            try_dimmed(&mut panel, &off_stays);
            panel.app().run("object.repeater.options", change.clone()).unwrap();
            assert_eq!(rects(&mut panel, &controls), before, "{change}: no control moves");
            enabled(&panel, &off_before, true);
            enabled(&panel, &off_after, false);
            enabled(&panel, &off_stays, false);
            try_dimmed(&mut panel, &off_after);
            try_dimmed(&mut panel, &off_stays);
        }
    }

    #[test]
    fn sunflower_uses_spacing_and_fixed_count_with_path_nodes_mode() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "sunflower", "pathOptions": {"mode": "nodes", "fixedCount": 0}})).unwrap();
        panel.frame();
        assert_eq!(option(&panel, "pathOptions")["mode"], json!("nodes"));
        assert!(panel.enabled_role("Spacing", Role::SPIN_BUTTON));
        assert!(panel.enabled_role("Fixed Count (0 = Auto)", Role::SPIN_BUTTON));
    }

    /// A dimmed option takes no edit and records no undo step, and says which option turns it on.
    #[test]
    fn a_dimmed_option_takes_no_edit_and_names_the_option_that_turns_it_on() {
        let mut panel = panel();
        panel.frame();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        let before = option(&panel, "toneRotation");
        panel.type_into("Tone Rotation", "90");
        assert_eq!(option(&panel, "toneRotation"), before);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps);

        let at = panel.rect_role("Tone Rotation", Role::SPIN_BUTTON).center();
        panel.frame_with(vec![egui::Event::PointerMoved(at)]);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        let shown: Vec<String> = panel.texts().into_iter().map(|(text, _)| text).collect();
        assert!(shown.iter().any(|text| text.contains("Turn on Rotate by Tone")), "{shown:?}");
    }

    /// Use Selected Template Group keeps its place, dimmed until one group of named areas is selected with the Repeater.
    #[test]
    fn the_template_group_button_stays_and_dims_without_a_template_group() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        fn rectangle(app: &mut VectorcraftApp, x: i32, side: i32, name: Option<&str>) -> u64 {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap();
            let node = vectorcraft_doc::NodeId(id);
            app.session
                .edit("Name", |doc, _| {
                    doc.node_mut(node).unwrap().name = name.map(str::to_owned);
                    Ok(())
                })
                .unwrap();
            id
        }
        let boundary = rectangle(&mut app, 0, 100, None);
        let source = rectangle(&mut app, 150, 10, Some("Tile"));
        let area = rectangle(&mut app, 170, 20, Some("Tile"));
        let group = app.run("object.group", json!({"ids": [area]})).unwrap()["id"].as_u64().unwrap();
        let areas = [rectangle(&mut app, 100, 10, Some("Tile")), rectangle(&mut app, 120, 10, Some("Other"))];
        let next = app.run("object.group", json!({"ids": areas})).unwrap()["id"].as_u64().unwrap();
        let made = json!({"ids": [boundary, source, group], "boundary": boundary, "geometry": "template", "templateId": group});
        let repeater = app.run("object.repeater.make", made).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [repeater]})).unwrap();
        let mut panel = Panel::new(app, show);
        let controls = [("Use Selected Template Group", Role::BUTTON), ("Release", Role::BUTTON)];
        let before = rects(&mut panel, &controls);
        assert!(!panel.enabled_role("Use Selected Template Group", Role::BUTTON), "no group is selected");
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.click_role("Use Selected Template Group", Role::BUTTON);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps);
        panel.app().run("select.set", json!({"ids": [repeater, next]})).unwrap();
        assert_eq!(rects(&mut panel, &controls), before);
        assert!(panel.enabled_role("Use Selected Template Group", Role::BUTTON), "the group has named areas");
        assert_eq!(option(&panel, "templateAreas"), json!(1));
        panel.click_role("Use Selected Template Group", Role::BUTTON);
        assert_eq!(option(&panel, "templateAreas"), json!(2), "the Repeater takes the selected group's areas");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);

        // In the Grid layout the Repeater keeps its template, so a resize stretches its copies whatever the option is.
        panel.app().run("object.repeater.options", json!({"geometry": "grid"})).unwrap();
        panel.frame();
        assert!(!panel.enabled_role(RESIZE_COUNT, Role::CHECK_BOX));
        assert!(panel.enabled_role("Vertical First", Role::CHECK_BOX));
    }

    #[test]
    fn copy_rotation_is_offered_in_every_layout() {
        let mut panel = panel();
        panel.frame();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.type_into("Copy Rotation", "30");
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        assert_eq!(option(&panel, "angle"), json!(0.0), "the grid's angle stays as it was");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("object.repeater.options", json!({"geometry": "alongPath"})).unwrap();
        panel.frame();
        panel.type_into("Copy Rotation", "-15");
        assert_eq!(option(&panel, "copyRotation"), json!(-15.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        panel.app().run("object.repeater.options", json!({"geometry": "recursion"})).unwrap();
        panel.frame();
        panel.type_into("Copy Rotation", "45");
        assert_eq!(option(&panel, "copyRotation"), json!(45.0));
    }

    #[test]
    fn release_gives_the_shapes_and_the_boundary_back() {
        let mut panel = panel();
        panel.frame();
        panel.click("Release");
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 2);
        assert!(st.selection.objects.iter().all(|id| matches!(st.doc.node(*id).unwrap().kind, vectorcraft_doc::NodeKind::Path { .. })));
    }

    #[test]
    fn with_no_repeater_selected_make_builds_one_from_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.enabled("Make"), "one object selected");
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        panel.click("Make");
        let mut app = panel.app();
        assert!(selected(&mut app).is_some());
    }
}
