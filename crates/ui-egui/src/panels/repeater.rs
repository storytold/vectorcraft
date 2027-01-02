//! Repeater panel (Window › Repeater): the Grid layout of the selected Repeater. Every control runs
//! `object.repeater.options`, so a change shows on the canvas at once as one undo step: Extent
//! (the cell's width and height, linked by the Constrain Width and Height Proportions link),
//! Hex Grid and its Gap (they set Space and Shift until one of those is edited; Match Shape Angle
//! also sets Rotation from the hexagon it repeats), Space, Shift,
//! Content, Rotation, Fixed Tile Count, Vertical First, Resize Changes Copy Count (a Repeater without this
//! option shows the `repeaterResizeChangesCount` preference), the four buttons that flip every other row or
//! column, Copy Rotation (every layout), Clipped Content and Distorted. The Sources section lists the shapes the
//! Repeater repeats, chooses which of them each copy shows (Selection), and adds, replaces, removes and moves them
//! (`object.repeater.editSources`). The footer runs Make
//! (`object.repeater.make`, on the selected shapes and a path, text object or image for them to fill), Release (`object.repeat.release`), Options…
//! (Repeat Options, a dialog with a preview), Expand (`object.repeat.expand`) and Convert to Symbol Set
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
//! and `object.repeater.geometry.paste`). Below Convert to Symbol Set, Create Mode chooses what Make
//! fills (the `repeaterCreateMode` preference): the largest object, the one selected first or none.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Bracket, Entry, Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::FieldGroup;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{Label, LengthUnits};
use craft::ui::sections::Section;
use craft::ui::text::{NumberField, NumberOutput, link_toggle};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::{MIN_FIXED_SEGMENT_GAP, applied_turn};
use vectorcraft_doc::{Document, NodeId};
#[cfg(test)]
pub(crate) use vectorcraft_ui_dialogs::panels::repeater::SHOWN_FLIP_ICONS;
pub(crate) use vectorcraft_ui_dialogs::panels::repeater::{FLIPS, RESIZE_COUNT, dimmed_for, hex_grids, layout_option};
use vectorcraft_ui_dialogs::panels::repeater::{
    MAXIMUM_SCALE, MINIMUM_SCALE, RESIZE_COUNT_TEMPLATE_NOTE, ROTATION, TONE_ROTATION, follows_boundary_path, row, row_unless,
    sources::selection_option,
};
use vectorcraft_ui_dialogs::range_note::note_range;

use super::properties::report_range;
use super::selection_len;
use super::transform::{nearer_quarter_turn, turned_flip_icons};
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;

pub const ID: &str = "repeater";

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

/// What [`RESIZE_COUNT`] does.
const RESIZE_COUNT_NOTE: &str = tl_later!(
    "Resizing this Repeater keeps the size of its copies and fits more or fewer of them. Fixed Tile Count fits the spacing to the new boundary. When off, resizing stretches the copies."
);

/// The icon and the English description of a flip of alternate grid `rows` (or columns) that is
/// `horizontal` (or vertical) along the axes of a grid turned by `angle` degrees. The icon draws
/// the grid rows or columns that the button mirrors as straight bands running across or down the
/// page, following the direction of those lines at the grid's Rotation, and shows the page direction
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

/// The key [`selection_info`] keeps its result for: document uid, revision, full selection and the preference
/// `repeaterResizeChangesCount`, which a Repeater without a Resize Changes Copy Count option of its own shows.
pub(crate) type InfoKey = (u64, u64, vectorcraft_doc::Selection, bool);

/// What the panel reads of the selection.
#[derive(Clone, Default)]
pub(crate) struct SelectionInfo {
    /// The first selected Repeater's options.
    options: Option<Value>,
    /// Whether more than one Repeat of any kind is selected.
    multiple_repeats: bool,
    /// Whether more than one Repeater is selected.
    multiple_repeaters: bool,
}

/// The first selected Repeater's options as `object.repeater.info` reports them.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn selected(app: &mut VectorcraftApp) -> Option<Value> {
    selection_info(app).options
}

/// The [`SelectionInfo`] of the active document, kept while its [`InfoKey`] stays the same.
fn selection_info(app: &mut VectorcraftApp) -> SelectionInfo {
    let Some(st) = app.session.active() else { return SelectionInfo::default() };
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
    let repeats = vectorcraft_engine::cmd::selected_repeats(&app.session);
    let (first, multiple_repeaters) = {
        let mut repeaters = repeater_ids(&st.doc, &repeats);
        (repeaters.next(), repeaters.next().is_some())
    };
    let options =
        first.and_then(|id| app.session.execute("object.repeater.info", &json!({ "ids": [id] })).ok()?["repeaters"].as_array()?.first().cloned());
    let value = SelectionInfo { options, multiple_repeats: repeats.len() > 1, multiple_repeaters };
    if !preview {
        app.canvas.repeater_info = Some((key, value.clone()));
    }
    value
}

/// Whether a Repeater is selected.
pub(crate) fn any_selected(app: &mut VectorcraftApp) -> bool {
    selection_info(app).options.is_some()
}

/// Runs an engine command of the panel; its error shows in the status bar.
fn command(app: &mut VectorcraftApp, id: &str, params: Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// The number that the field of `out` committed this pass. The message of a number past its range goes to `alert`.
fn committed(ui: &Ui, out: &NumberOutput, alert: &mut Option<String>) -> Option<f64> {
    note_range(ui, out.out_of_range.as_ref(), alert);
    out.events.committed().copied().flatten()
}

/// A percentage or angle field: the number committed this pass, as [`committed`] gives it.
fn number(ui: &mut Ui, name: &str, value: f64, unit: &'static str, range: std::ops::RangeInclusive<f64>, alert: &mut Option<String>) -> Option<f64> {
    number_unless(ui, name, value, unit, range, None, alert)
}

/// A [`number`] field, dimmed while `off` gives a reason.
fn number_unless(
    ui: &mut Ui,
    name: &str,
    value: f64,
    unit: &'static str,
    range: std::ops::RangeInclusive<f64>,
    off: Option<&'static str>,
    alert: &mut Option<String>,
) -> Option<f64> {
    let field = NumberField::new(name.to_owned(), Bind::given(Some(value))).unit(unit).range(range);
    let out = dimmed_for(field, name, off).show(ui);
    committed(ui, &out, alert)
}

/// The reason Scaled Path and Rotation give while [`follows_boundary_path`] is true.
const OWN_PATH_NOTE: &str = tl_later!("Set Shape to Line, Ellipse or Rectangle to use this option.");

fn show_path_options(
    ui: &mut Ui,
    layout: &str,
    radial: bool,
    options: &Value,
    lengths: LengthUnits,
    edits: &mut Vec<Value>,
    alert: &mut Option<String>,
) {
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
    // A fixed number of guides sets the distance between them.
    let fitted = if layout == "offsetPath" && value("fixedStripes") != 0.0 {
        Some(tl!("Set Fixed Stripes to 0 to use this option."))
    } else {
        (wave && value("fixedSegments") != 0.0).then(|| tl!("Set Fixed Segments to 0 to use this option."))
    };
    let distance_fields = [
        ("shift", tl!("Shift:"), !sunflower, by_nodes, -1e6..=1e6),
        ("spacing", tl!("Spacing:"), true, by_nodes.or(counted), 0.001..=1e6),
        ("gap", tl!("Gap:"), !along && !radial, fitted, min_gap..=1e6),
        ("amplitude", tl!("Amplitude:"), wave, None, 0.0..=1e6),
    ];
    // A Gap typed in the same pass as a Fixed Segment Gap click is committed first.
    let mut typed_gap = None;
    for (key, heading, show, off, range) in distance_fields {
        if show {
            row_unless(ui, heading, off, |ui, name| {
                let field = NumberField::length(name.to_owned(), Bind::given(Some(value(key))), lengths).range(range.clone());
                let out = dimmed_for(field, name, off).show(ui);
                if let Some(v) = committed(ui, &out, alert) {
                    if key == "gap" {
                        typed_gap = Some(v);
                    }
                    edit(json!({ key: v }));
                }
            });
        }
    }
    row(ui, tl!("Copy Scale:"), |ui, name| {
        if let Some(v) = number(ui, name, value("scaling"), "%", 0.0..=1000.0, alert) {
            edit(json!({ "scaling": v }));
        }
    });
    if wave {
        row(ui, tl!("Frequency:"), |ui, name| {
            if let Some(v) = number(ui, name, value("frequency"), "", 0.1..=256.0, alert) {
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
                if let Some(v) = number_unless(ui, name, value(key), "", 0.0..=max, off, alert) {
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

fn show_radial_options(ui: &mut Ui, layout: &str, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>, alert: &mut Option<String>) {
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
                if let Some(v) = committed(ui, &out, alert) {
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
                if let Some(v) = number_unless(ui, name, value(key), unit, range.clone(), off, alert) {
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
                if let Some(v) = number(ui, name, value(key), "", range.clone(), alert) {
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

fn show_scatter_options(ui: &mut Ui, layout: &str, info: &Value, lengths: LengthUnits, edits: &mut Vec<Value>, alert: &mut Option<String>) {
    let options = &info["scatterOptions"];
    for (key, heading, show, range) in [
        ("count", tl!("Count:"), true, 1.0..=100_000.0),
        ("seed", tl!("Random Seed:"), true, 0.0..=f64::from(u32::MAX)),
        ("baseX", tl!("Base X:"), layout == "halton", 2.0..=257.0),
        ("baseY", tl!("Base Y:"), layout == "halton", 2.0..=257.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, options[key].as_f64().unwrap_or(0.0), "", range.clone(), alert) {
                    edits.push(json!({ "scatterOptions": {key: v.round() as u32} }));
                }
            });
        }
    }
    row(ui, tl!("Minimum Separation:"), |ui, name| {
        let value = options["minimumSeparation"].as_f64().unwrap_or(0.0);
        let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).range(0.0..=1e6).show(ui);
        if let Some(v) = committed(ui, &out, alert) {
            edits.push(json!({ "scatterOptions": { "minimumSeparation": v } }));
        }
    });
    row(ui, tl!("Copy Scale:"), |ui, name| {
        let value = info["pathOptions"]["scaling"].as_f64().unwrap_or(100.0);
        if let Some(v) = number(ui, name, value, "%", 0.0..=1000.0, alert) {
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

fn show_shape_options(ui: &mut Ui, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>, alert: &mut Option<String>) {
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
            edits.extend(committed(ui, &out, alert).map(|v| json!({ "shapeOptions": { key: v } })));
        });
    }
    row(ui, tl!("Rings (0 = Auto):"), |ui, name| {
        let value = options["rings"].as_f64().unwrap_or_default();
        edits.extend(number(ui, name, value, "", 0.0..=1024.0, alert).map(|v| json!({ "shapeOptions": { "rings": v.round() as u32 } })));
    });
}

fn show_recursion_options(ui: &mut Ui, info: &Value, lengths: LengthUnits, edits: &mut Vec<Value>, alert: &mut Option<String>) {
    let options = &info["recursionOptions"];
    let minimum = options["minSize"].as_f64().unwrap_or(4.0);
    let maximum = options["maxSize"].as_f64().unwrap_or(32.0);
    for (key, label, value, range) in
        [("minSize", tl!("Minimum Tile Size:"), minimum, 0.001..=maximum), ("maxSize", tl!("Maximum Tile Size:"), maximum, minimum..=1e6)]
    {
        row(ui, label, |ui, name| {
            let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).range(range.clone()).show(ui);
            edits.extend(committed(ui, &out, alert).map(|v| json!({ "recursionOptions": { key: v } })));
        });
    }
    row(ui, tl!("Tolerance:"), |ui, name| {
        let value = options["tolerance"].as_f64().unwrap_or(0.1) * 100.0;
        edits.extend(number(ui, name, value, "%", 0.0..=100.0, alert).map(|v| json!({ "recursionOptions": { "tolerance": v / 100.0 } })));
    });
    row(ui, tl!("Copy Scale:"), |ui, name| {
        let value = info["pathOptions"]["scaling"].as_f64().unwrap_or(100.0);
        edits.extend(number(ui, name, value, "%", 0.0..=1000.0, alert).map(|v| json!({ "pathOptions": { "scaling": v } })));
    });
    let out = Checkbox::new(Bind::given(options["sampleColors"] == true)).label(tl!("Sample Colors")).id_salt("sampleColors").show(ui);
    edits.extend(out.events.committed().map(|on| json!({ "recursionOptions": { "sampleColors": on } })));
}

/// Shows the Repeater panel for the current selection.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let selection = selection_info(app);
    let Some(r) = selection.options.as_ref() else {
        idle(app, ui, &selection);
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
    let mut range = None;
    let alert = &mut range;
    let template = selected_template(app);
    let (actions, make_reason) = actions_enabled(app, true);
    // The fields belong to this Repeater, so an unfinished value is dropped when the panel shows another one. In another
    // document, or after File › Revert, Undo, Redo or a rollback, the same id can name another Repeater.
    let shown = app.session.active().map(|st| (st.uid, st.reverts, st.history_restores, st.rollbacks, r["id"].as_u64()));
    let drawing = app.session.active().zip(r["id"].as_u64()).map(|(st, id)| {
        let restores = [st.reverts, st.history_restores, st.rollbacks];
        (st.doc.clone(), (st.uid, vectorcraft_doc::NodeId(id), restores))
    });
    let mut source_list = std::mem::take(&mut app.canvas.repeater_sources);
    let mut source_edit = None;
    FieldGroup::new(tl!("Repeater")).id_salt(shown).show(ui, |ui, _| {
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
                row(ui, label, |ui, name| edits.extend(number(ui, name, num(key), "%", -1000.0..=1000.0, alert).map(|v| json!({ key: v }))));
            }
            row(ui, tl!("Content:"), |ui, name| {
                edits.extend(number(ui, name, num("content"), "%", 0.0..=1000.0, alert).map(|v| json!({ "content": v })))
            });
            row(ui, tl!(ROTATION), |ui, name| {
                edits.extend(number(ui, name, num("angle"), "°", -360.0..=360.0, alert).map(|v| json!({ "angle": v })))
            });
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
            row(ui, tl!("Flip:"), |ui, _| {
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
            });
        } else {
            let geometry = serde_json::from_value::<vectorcraft_doc::repeater::RepeaterGeometry>(r["geometry"].clone()).unwrap_or_default();
            if layout == "shapes" {
                show_shape_options(ui, &r["shapeOptions"], lengths, &mut edits, alert);
                show_path_options(ui, layout, true, &r["pathOptions"], lengths, &mut edits, alert);
            } else if layout == "recursion" {
                show_recursion_options(ui, r, lengths, &mut edits, alert);
            } else if layout == "template" {
                let label = tl!("Use Selected Template Group");
                let off = template.is_none().then(|| tl!("Select one group that has named template areas."));
                if dimmed_for(Button::new(label), label, off).show(ui).clicked()
                    && let Some(id) = template
                {
                    edits.push(json!({ "templateId": id }));
                }
            } else if geometry.is_scatter() {
                show_scatter_options(ui, layout, r, lengths, &mut edits, alert);
            } else {
                let radial = geometry.is_radial();
                show_path_options(ui, layout, radial, &r["pathOptions"], lengths, &mut edits, alert);
                if radial {
                    show_radial_options(ui, layout, &r["radialOptions"], lengths, &mut edits, alert);
                }
            }
            let own_path = follows_boundary_path(layout, &r["pathOptions"]).then(|| tl!(OWN_PATH_NOTE));
            row_unless(ui, tl!(ROTATION), own_path, |ui, name| {
                edits.extend(number_unless(ui, name, num("angle"), "°", -360.0..=360.0, own_path, alert).map(|v| json!({ "angle": v })));
            });
        }
        row(ui, tl!("Copy Rotation:"), |ui, name| {
            edits.extend(number(ui, name, num("copyRotation"), "°", -360.0..=360.0, alert).map(|v| json!({ "copyRotation": v })));
        });
        for (key, label) in [("clipped", tl!("Clipped Content")), ("distorted", tl!("Distorted"))] {
            let check = Checkbox::new(Bind::given(flag(key))).label(label).id_salt(key).show(ui);
            edits.extend(check.events.committed().map(|on| json!({ key: on })));
        }
        let modes = [Entry::new("none", tl!("None")), Entry::new("backdropContent", tl!("Backdrop Content"))];
        for (key, heading) in [("colorizer", tl!("Colorizer:")), ("scaling", tl!("Scaling:"))] {
            row(ui, heading, |ui, name| {
                let mode = if r[key] == "backdropContent" { "backdropContent" } else { "none" };
                let selected = Select::new(name.to_owned(), Bind::given(mode), &modes).show(ui).events.committed().copied();
                edits.extend(selected.map(|v| json!({ key: v })));
            });
        }
        let unscaled = (r["scaling"] != "backdropContent").then(|| tl!("Set Scaling to Backdrop Content to use this option."));
        for (key, heading) in [("scaleMin", tl!(MINIMUM_SCALE)), ("scaleMax", tl!(MAXIMUM_SCALE))] {
            row_unless(ui, heading, unscaled, |ui, name| {
                edits.extend(number_unless(ui, name, num(key), "%", 0.0..=1000.0, unscaled, alert).map(|v| json!({ key: v })));
            });
        }
        let rotate = flag("rotateByTone");
        let out = Checkbox::new(Bind::given(rotate)).label(tl!("Rotate by Tone")).show(ui);
        edits.extend(out.events.committed().map(|on| json!({ "rotateByTone": on })));
        let unturned = (!rotate).then(|| tl!("Turn on Rotate by Tone to use this option."));
        row_unless(ui, tl!(TONE_ROTATION), unturned, |ui, name| {
            edits.extend(number_unless(ui, name, num("toneRotation"), "°", -360.0..=360.0, unturned, alert).map(|v| json!({ "toneRotation": v })));
        });
        let copies = r["copies"].as_u64().unwrap_or(0);
        Text::new(if copies == 1 { tl!("1 copy").to_owned() } else { format!("{copies} {}", tl!("copies")) }).shade(Shade::Muted).show(ui);
        // The group's id changes with the Repeater and with Undo, so the section keeps its open state outside it.
        let mut open = !source_list.closed;
        Section::new(tl!("Sources")).open(Bind::bound(&mut open)).show(ui, |ui, _| {
            if let Some((doc, repeater)) = &drawing {
                source_edit = source_list.show(ui, doc, *repeater);
            }
            edits.extend(selection_option(ui, r));
        });
        source_list.closed = !open;
        Divider::horizontal().show(ui);
        run = action_row(app, ui, actions, make_reason.as_ref(), None, &selection);
    });
    app.canvas.repeater_sources = source_list;
    report_range(app, range);
    for mut patch in edits {
        patch["ids"] = json!([r["id"]]);
        command(app, "object.repeater.options", patch);
    }
    if let Some(edit) = source_edit {
        command(app, "object.repeater.editSources", edit);
    }
    if let Some(on) = link {
        super::transform::set_pref(app, "constrainProportions", on);
    }
    if let Some(id) = run {
        run_action(app, id, Some(r));
    }
}

/// No Repeater selected: how to make one, the Repeater tool, what new Repeaters start with as their
/// [`RESIZE_COUNT`] option and the footer's icon buttons.
fn idle(app: &mut VectorcraftApp, ui: &mut Ui, selection: &SelectionInfo) {
    Text::new(tl!(
        "Select the shapes to repeat and a path, text object or image for them to fill, then click Make. Or select the shapes, choose the Repeater tool and click what to fill."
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
    let action = action_row(app, ui, actions, make_reason.as_ref(), no_document.as_deref(), selection);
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
/// of the button clicked. A tooltip names the shortcut when it acts on the same objects as the click.
fn action_row(
    app: &VectorcraftApp,
    ui: &mut Ui,
    enabled: [bool; 5],
    make_reason: Option<&Label>,
    no_document: Option<&str>,
    selection: &SelectionInfo,
) -> Option<&'static str> {
    let mut clicked = None;
    Row::new().show(ui, |ui, _| {
        for ((label, icon, id), on) in ACTIONS.into_iter().zip(enabled) {
            let label = tl!(label);
            let names_shortcut = match id {
                "object.repeat.release" | "object.repeat.expand" => !selection.multiple_repeats,
                TO_SYMBOL_SET => !selection.multiple_repeaters,
                _ => true,
            };
            let tip = TooltipSpec::new(if names_shortcut { crate::menus::name_with_keys(app, label, id) } else { label.to_owned() });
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

/// Runs the footer button command `id`: Make on the selection; Options… (the Repeat Options dialog),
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

/// Two of the panel menu's rows that no catalog command names, run by [`run`]: Save Geometry Style… and
/// Save Geometry Preset….
const SAVE_STYLE: &str = "ui.repeater.saveGeometryStyle";
const SAVE_PRESET: &str = "ui.repeater.saveGeometryPreset";
/// The rows of the panel menu's Create Mode submenu, run by [`run`] with the mode as the param `mode`.
const CREATE_MODE: &str = "ui.repeater.createMode";
/// The preference that holds the Create Mode.
const CREATE_MODE_KEY: &str = "repeaterCreateMode";
/// Each value of [`CREATE_MODE_KEY`] with the label of its row.
const CREATE_MODES: [(&str, &str); 3] = [
    ("largest", tl_later!("Create in Largest Object")),
    ("first", tl_later!("Create in First Selected")),
    ("all", tl_later!("Create from All Selected")),
];

/// The command of the Create Mode row that chooses `mode`.
fn create_mode_ref(mode: &str) -> CommandRef {
    CommandRef::with_params(CREATE_MODE, json!({ "mode": mode }))
}

/// The id of the Repeater the panel shows: the first one selected, in the order
/// `object.repeater.info` lists them. The fields, the footer and the panel menu act on it.
fn shown_id(app: &VectorcraftApp) -> Option<u64> {
    let doc = &app.session.active()?.doc;
    repeater_ids(doc, &vectorcraft_engine::cmd::selected_repeats(&app.session)).next()
}

/// The ids of the Repeaters in `repeats`, in selection order.
fn repeater_ids<'a>(doc: &'a Document, repeats: &'a [NodeId]) -> impl Iterator<Item = u64> + 'a {
    repeats
        .iter()
        .copied()
        .filter(move |id| {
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
    /// The Create Mode submenu, with a checked row for the mode in the preferences.
    CreateMode,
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
        MenuLine::Separator,
        MenuLine::CreateMode,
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
            MenuLine::CreateMode => {
                let rows = CREATE_MODES.iter().map(|(mode, _)| PanelRow::Command(create_mode_ref(mode))).collect();
                PanelRow::Submenu(tl!("Create Mode").into(), rows)
            }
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
    let chosen = vectorcraft_engine::cmd::repeater_create_mode(&app.session.prefs);
    for (mode, label) in CREATE_MODES {
        states.set(create_mode_ref(mode), CommandState::new().title(tl!(label)).checked(chosen == mode));
    }
}

/// Opens a name dialog to save the geometry of the Repeater named by `params.id` in the active
/// document. Null parameters or an object with a missing or null ID use the shown Repeater.
/// Other parameter types and invalid targets return an error before opening a dialog.
/// OK saves only while the original document is active (`__doc`).
/// A Create Mode row sets the preference, and gives an error for a mode that is not in the submenu.
/// `None` for other commands.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == CREATE_MODE {
        return Some(crate::prefs_dialog::moved::set(app, CREATE_MODE_KEY, params["mode"].clone()));
    }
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

    include!("../tests/support/panels/repeater/tests.rs");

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

    /// A number past a field's limit becomes the limit, and the status bar names the range. A number in the range leaves
    /// the status bar as it is.
    #[test]
    fn a_number_past_its_limit_names_the_range() {
        use craft::ui::runtime::env::{Env, UnitKind};
        use craft::ui::text::TextWords;

        let mut panel = panel();
        let env = Env::of_root(panel.ctx());
        let (words, units) = (env.words::<TextWords>(), env.units());
        let with_unit = |n: f64, unit: &str| words.range_end.fill(&[("n", &units.number(n, 0..=3)), ("unit", unit)]);
        let between = |low: f64, high: f64, unit: &str| words.range_value.fill(&[("low", &with_unit(low, unit)), ("high", &with_unit(high, unit))]);
        panel.app().status("unchanged");
        panel.type_into("Rotation", "90");
        assert_eq!(option(&panel, "angle"), json!(90.0));
        assert_eq!(panel.app().ui.status, "unchanged");
        panel.type_into("Rotation", "999");
        assert_eq!(option(&panel, "angle"), json!(360.0));
        assert_eq!(panel.app().ui.status, between(-360.0, 360.0, "°"));
        panel.type_into("Content", "-5");
        assert_eq!(option(&panel, "content"), json!(0.0));
        assert_eq!(panel.app().ui.status, between(0.0, 1000.0, "%"));

        panel.app().run("object.repeater.options", json!({"geometry": "sunflower"})).unwrap();
        panel.frame();
        // A number without a unit.
        panel.type_into("Density", "20");
        assert_eq!(option(&panel, "radialOptions")["density"], json!(8.0));
        let plain = words.range_number.fill(&[("low", &units.number(0.125, 0..=3)), ("high", &units.number(8.0, 0..=3))]);
        assert_eq!(panel.app().ui.status, plain);
        panel.type_into("Inner Radius", "-5");
        assert_eq!(option(&panel, "radialOptions")["innerRadius"], json!(0.0));
        let points = |n| units.text(UnitKind::Points, n, 0..=3);
        assert_eq!(panel.app().ui.status, words.range_value.fill(&[("low", &points(0.0)), ("high", &points(1e6))]));
    }

    /// Release and Expand name their shortcuts while one Repeat is selected, alone or with other objects.
    #[test]
    fn release_and_expand_name_their_shortcuts_while_one_repeat_is_selected() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut panel = panel();
        let actions = [("Release", "object.repeat.release", "Shift+F11"), ("Expand", "object.repeat.expand", "Shift+F12")];
        let tips = actions.map(|(label, id, shortcut)| {
            panel.app().run("shortcuts.set", json!({"id": id, "shortcut": shortcut, "force": true})).unwrap();
            (label, crate::keymap::with_keys(label, &[craft::keymap::Chord::parse(shortcut).unwrap()]))
        });
        let repeater = selected(&mut panel.app()).unwrap()["id"].clone();
        for (label, named) in &tips {
            let shown = tip(&mut panel, label);
            assert!(shown.lines().any(|line| line == named.as_str()), "{named} in {shown:?}");
        }
        for (command, params, repeats) in
            [("edit.duplicate", json!({"dx": 200}), 2), ("shape.rectangle", json!({"x": 150, "y": 150, "width": 10, "height": 10}), 1)]
        {
            let mut app = panel.app();
            app.run("select.set", json!({"ids": [repeater]})).unwrap();
            app.run(command, params).unwrap();
            let made = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).next().unwrap();
            app.run("select.set", json!({"ids": [repeater, made]})).unwrap();
            assert_eq!(selection_len(&app), 2, "after {command}");
            assert_eq!(vectorcraft_engine::cmd::selected_repeats(&app.session).len(), repeats, "after {command}");
            drop(app);
            panel.frame();
            for (label, named) in &tips {
                let shown = tip(&mut panel, label);
                let wanted = if repeats == 1 { named.as_str() } else { *label };
                assert!(shown.lines().any(|line| line == wanted), "{wanted} after {command} in {shown:?}");
                if repeats == 2 {
                    assert!(!shown.lines().any(|line| line == named.as_str()), "{named} after {command} in {shown:?}");
                }
            }
        }
    }

    #[test]
    fn options_names_its_shortcut_with_several_repeats_selected() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut panel = panel();
        panel.app().run("edit.duplicate", json!({"dx": 200})).unwrap();
        panel.app().run("select.all", json!({})).unwrap();
        assert_eq!(vectorcraft_engine::cmd::selected_repeats(&panel.app().session).len(), 2);
        panel.app().run("shortcuts.set", json!({"id": "object.repeat.options", "shortcut": "Shift+F11", "force": true})).unwrap();
        panel.frame();
        let named = crate::keymap::with_keys("Options…", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
        let shown = tip(&mut panel, "Options…");
        assert!(shown.lines().any(|line| line == named), "{named} in {shown:?}");
    }

    #[test]
    fn convert_names_its_shortcut_while_one_repeater_is_selected() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut panel = panel();
        let repeater = shown_id(&panel.app()).unwrap();
        panel.app().run("shape.rectangle", json!({"x": 150, "y": 150, "width": 10, "height": 10})).unwrap();
        let radial = panel.app().run("object.repeat.radial", json!({"instances": 6, "radius": 60})).unwrap()["id"].clone();
        panel.app().run("select.set", json!({"ids": [repeater, radial]})).unwrap();
        assert_eq!(vectorcraft_engine::cmd::selected_repeats(&panel.app().session).len(), 2);
        panel.app().run("shortcuts.set", json!({"id": TO_SYMBOL_SET, "shortcut": "Shift+F11", "force": true})).unwrap();
        panel.frame();
        let named = crate::keymap::with_keys("Convert to Symbol Set", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
        let shown = tip(&mut panel, "Convert to Symbol Set");
        assert!(shown.lines().any(|line| line == named), "{named} in {shown:?}");

        let mut app = panel.app();
        app.run("select.set", json!({"ids": [repeater]})).unwrap();
        app.run("edit.duplicate", json!({"dx": 200})).unwrap();
        let copy = shown_id(&app).unwrap();
        assert_ne!(copy, repeater);
        assert!(is_repeater(&app, copy));
        app.run("select.set", json!({"ids": [repeater, copy]})).unwrap();
        assert_eq!(vectorcraft_engine::cmd::selected_repeats(&app.session).len(), 2);
        drop(app);
        panel.frame();
        let shown = tip(&mut panel, "Convert to Symbol Set");
        assert!(shown.lines().any(|line| line == "Convert to Symbol Set"), "{shown:?}");
        assert!(!shown.lines().any(|line| line == named), "{named} in {shown:?}");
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
    /// the other, and Options… opens Repeat Options.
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
        let options = craft::ui::dialog::dialog_id(crate::dialogs::repeater_options::KEY);
        assert!(panel.app().dialogs().unwrap().with(|host| host.open_serial(options).is_some()), "Options… opens Repeat Options");
    }

    include!("../tests/support/panels/repeater/sources.rs");

    /// The shown Repeater's sources, in order.
    fn sources(panel: &Panel) -> Vec<NodeId> {
        let app = panel.app();
        let repeater = NodeId(shown_id(&app).unwrap());
        let doc = &app.session.active().unwrap().doc;
        vectorcraft_ui_dialogs::panels::repeater::sources::repeated_art(doc, repeater).unwrap().iter().map(|source| source.id).collect()
    }

    /// Distorted is a check box of the panel, next to Clipped Content.
    #[test]
    fn distorted_is_set_in_the_panel() {
        let mut panel = panel();
        panel.click("Distorted");
        assert_eq!(option(&panel, "distorted"), json!(true));
        panel.click("Distorted");
        assert_eq!(option(&panel, "distorted"), json!(false));
    }

    /// The Sources section stays closed after Undo, which gives the panel's fields new ids.
    #[test]
    fn a_closed_sources_section_stays_closed() {
        let mut panel = sources_panel();
        assert!(panel.shows("Add Symbol"));
        panel.click_role("Sources", Role::BUTTON);
        panel.advance(1.0);
        panel.frame();
        assert!(!panel.shows("Add Symbol"), "the header closes it");
        panel.app().run("object.repeater.options", json!({"clipped": false})).unwrap();
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!panel.shows("Add Symbol"));
    }

    /// Each source button acts on the selected source, and changes nothing while it is dimmed.
    #[test]
    fn the_source_buttons_act_only_where_they_can() {
        let mut panel = sources_panel();
        let order = sources(&panel);
        let reversed = [order[1], order[0]];
        let press = |panel: &mut Panel, name: &str, on: bool| {
            let undo = steps(panel);
            assert_eq!(panel.enabled_role(name, Role::BUTTON), on, "{name}");
            panel.click_role(name, Role::BUTTON);
            panel.frame();
            assert_eq!(steps(panel), undo + usize::from(on), "{name}");
            sources(panel)
        };
        for name in ["Replace", "Remove", "Move Earlier", "Move Later"] {
            assert_eq!(press(&mut panel, name, false), order, "no source is selected");
        }
        panel.click("First");
        assert_eq!(press(&mut panel, "Replace", false), order);
        assert_eq!(press(&mut panel, "Add Symbol", false), order);
        assert_eq!(press(&mut panel, "Move Earlier", false), order);
        assert_eq!(press(&mut panel, "Move Later", true), reversed);
        assert_eq!(press(&mut panel, "Move Later", false), reversed);
        assert_eq!(press(&mut panel, "Move Earlier", true), order);
        assert_eq!(press(&mut panel, "Remove", true), [order[1]]);
        panel.click("Second");
        assert_eq!(press(&mut panel, "Remove", false), [order[1]], "a Repeater keeps its only source");
    }

    /// Add Symbol needs a symbol and puts it last. Replace needs a source too and puts the symbol where the source was.
    #[test]
    fn add_and_replace_use_the_chosen_symbol() {
        /// Which of the Repeater's sources are instances of Dot.
        fn dots(panel: &Panel) -> Vec<bool> {
            let ids = sources(panel);
            let app = panel.app();
            let doc = &app.session.active().unwrap().doc;
            ids.iter().map(|id| matches!(&doc.node(*id).unwrap().kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Dot")).collect()
        }
        let mut panel = sources_panel();
        let repeater = shown_id(&panel.app()).unwrap();
        let extra = panel.app().run("shape.rectangle", json!({"x": 185, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        panel.app().run("symbol.new", json!({"name": "Dot", "ids": [extra]})).unwrap();
        panel.app().run("select.set", json!({"ids": [repeater]})).unwrap();
        panel.frame();
        assert!(!panel.enabled_role("Add Symbol", Role::BUTTON), "no symbol is chosen");
        panel.click("Symbol");
        panel.click("Dot");
        assert_eq!(source_buttons(&panel), [false; 4], "a symbol alone");
        panel.click("First");
        assert_eq!(source_buttons(&panel), [true, true, false, true], "a symbol and the first source");
        panel.click_role("Replace", Role::BUTTON);
        panel.frame();
        assert_eq!(dots(&panel), [true, false]);
        panel.click_role("Add Symbol", Role::BUTTON);
        panel.frame();
        assert_eq!(dots(&panel), [true, false, true]);
    }

    /// The selected source and the chosen symbol belong to the Repeater they were chosen for.
    #[test]
    fn another_repeater_starts_with_no_source_selected() {
        let mut panel = sources_panel();
        panel.click("First");
        assert_eq!(source_buttons(&panel), [false, true, false, true]);
        panel.app().run("edit.duplicate", json!({"dx": 200})).unwrap();
        panel.frame();
        assert_eq!(source_buttons(&panel), [false; 4]);
    }

    /// After Undo an id can name another source or Repeater, so no source is selected and no symbol is chosen.
    #[test]
    fn undo_drops_the_selected_source_and_the_symbol() {
        let mut panel = sources_panel();
        let repeater = shown_id(&panel.app()).unwrap();
        let extra = panel.app().run("shape.rectangle", json!({"x": 185, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
        panel.app().run("symbol.new", json!({"name": "Dot", "ids": [extra]})).unwrap();
        panel.app().run("select.set", json!({"ids": [repeater]})).unwrap();
        panel.frame();
        panel.click("Symbol");
        panel.click("Dot");
        panel.click("First");
        panel.click_role("Move Later", Role::BUTTON);
        panel.frame();
        assert_eq!(source_buttons(&panel), [true, true, true, false]);
        assert!(panel.enabled_role("Add Symbol", Role::BUTTON));
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(source_buttons(&panel), [false; 4]);
        assert!(!panel.enabled_role("Add Symbol", Role::BUTTON));
    }

    /// Delete and Backspace in the list remove the selected source and never the Repeater.
    #[test]
    fn the_delete_keys_remove_the_selected_source() {
        use egui::{Key, Modifiers};
        for key in [Key::Delete, Key::Backspace] {
            let mut panel = sources_panel();
            let order = sources(&panel);
            panel.click("First");
            panel.key(key, Modifiers::NONE);
            panel.frame();
            assert_eq!(sources(&panel), [order[1]], "{key:?}");
            panel.click("Second");
            panel.key(key, Modifiers::NONE);
            panel.frame();
            assert_eq!(sources(&panel), [order[1]], "a Repeater keeps its only source");
        }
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

    /// The Create Mode rows of the panel menu set what Make fills: one row is checked, the preferences file is written,
    /// and Make's button follows the mode at once.
    #[test]
    fn the_create_mode_rows_set_what_make_fills() {
        let panel = panel();
        let mut app = panel.app();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
        let checked = |app: &VectorcraftApp| {
            let mut states = CommandStates::new();
            menu_states(app, &mut states);
            CREATE_MODES.map(|(mode, _)| states.get(&create_mode_ref(mode)).unwrap().is_checked().unwrap())
        };
        assert_eq!(checked(&app), [true, false, false]);
        assert!(make_eligible(&mut app).unwrap().is_err(), "one object has nothing to fill");
        app.prefs_changed = false;
        run_row(&mut app, "Create from All Selected");
        assert_eq!(checked(&app), [false, false, true]);
        assert!(app.prefs_changed);
        assert_eq!(make_eligible(&mut app), Some(&Ok(())), "one object repeats without a boundary");
        run_row(&mut app, "Create in First Selected");
        assert_eq!(checked(&app), [false, true, false]);
        assert!(app.run(CREATE_MODE, json!({"mode": "none"})).is_err());
        assert_eq!(checked(&app), [false, true, false], "an unknown mode changes nothing");
        // A mode that a saved preference names and this build does not know.
        app.session.prefs.repeater_create_mode = "smallest".into();
        assert_eq!(checked(&app), [true, false, false], "Make fills the largest object");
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
        let mut panel = panel();
        let mut app = panel.app();
        let before = selected(&mut app).unwrap();
        assert!(app.canvas.repeater_info.is_some());
        let reads = SELECTED_READS.with(|n| n.get());
        assert_eq!(selected(&mut app), Some(before.clone()));
        SELECTED_READS.with(|n| assert_eq!(n.get(), reads));
        drop(app);
        panel.frame();
        panel.frame();
        SELECTED_READS.with(|n| assert_eq!(n.get(), reads, "unchanged frames reuse the Repeat count"));
        let mut app = panel.app();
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
        let reads = SELECTED_READS.with(|n| n.get());
        drop(app);
        panel.frame();
        panel.frame();
        SELECTED_READS.with(|n| assert_eq!(n.get(), reads, "idle frames reuse the empty selection"));
        let mut app = panel.app();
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

    /// Typing a quarter turn into Rotation swaps the icons in the open panel. The description of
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

        panel.type_into("Rotation", "90");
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

    /// The flip buttons are on one line, start in the column of the fields and have a label beside them. They fit in a
    /// panel of the narrowest width.
    #[test]
    fn the_flip_buttons_stand_in_the_field_column() {
        let mut panel = panel();
        for width in [300.0, crate::panel_docking::PANEL_MIN_WIDTH] {
            panel.exact_window(egui::vec2(width, 900.0));
            panel.frame();
            panel.frame();
            let field = panel.rect_role("Rotation", Role::SPIN_BUTTON);
            let buttons = FLIPS.map(|(_, label, ..)| panel.rect(label));
            assert!(buttons[0].left() >= field.left() - 1.0, "{width}: {buttons:?} start left of {field:?}");
            assert!(buttons.windows(2).all(|pair| pair[0].right() <= pair[1].left()), "{width}: {buttons:?}");
            assert!(buttons[1..].iter().all(|button| button.y_range() == buttons[0].y_range()), "{width}: {buttons:?}");
            assert!(buttons[3].right() <= width, "{width}: {buttons:?}");
            assert!(panel.painted("Flip").iter().any(|label| label.right() <= buttons[0].left()), "{width}: {:?}", panel.texts());
        }
    }

    /// The panel shows the options it shares with Repeat Options in that dialog's order, which
    /// `the_rows_are_in_the_order_of_the_panel` checks there.
    #[test]
    fn the_options_are_in_the_order_of_repeat_options() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({ "hexGrid": "auto" })).unwrap();
        panel.exact_window(egui::vec2(300.0, 1600.0));
        panel.frame();
        panel.frame();
        let labels = [
            "Extent W",
            "Extent H",
            "Hex Grid",
            "Gap",
            "Space X",
            "Space Y",
            "Shift X",
            "Shift Y",
            "Content",
            "Rotation",
            "Fixed Tile Count",
            "Vertical First",
            "Resize Changes Copy Count",
            "Flip",
            "Copy Rotation",
            "Colorizer",
            "Scaling",
            "Minimum Scale",
            "Maximum Scale",
            "Rotate by Tone",
            "Tone Rotation",
        ];
        let tops = labels.map(|label| match panel.painted(label)[..] {
            [at] => at.top(),
            ref found => panic!("{label} is painted at {found:?}: {:?}", panel.texts()),
        });
        assert!(tops.is_sorted_by(|above, below| above < below), "{:?}", labels.iter().zip(tops).collect::<Vec<_>>());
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
                    (None, true) => "dc-flip-left-right".to_owned(),
                    (None, false) => "dc-flip-top-bottom".to_owned(),
                    (Some(band), true) => format!("{band}-left-right"),
                    (Some(band), false) => format!("{band}-top-bottom"),
                };
                SHOWN_FLIP_ICONS.with(|shown| {
                    let shown = shown.borrow();
                    assert!(
                        shown.contains(&(key, expected.as_str())),
                        "{label} with {shift_key} at {shift}% and Rotation {angle} should show {expected}, but shows {shown:?}"
                    );
                });
            }
        }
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
}
