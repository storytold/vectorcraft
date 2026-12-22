//! Repeater panel (Window › Repeater): the Grid layout of the selected Repeater. Every control runs
//! `object.repeater.options`, so a change shows on the canvas at once as one undo step: Extent
//! (the cell's width and height, linked by the Constrain Width and Height Proportions link),
//! Space, Shift, Content, Angle, Fixed Tile Count, Vertical First, Clipped Content and the four
//! buttons that flip every other row or column. The footer runs Make (`object.repeater.make`, two
//! or more objects selected), the Repeater tool (`object.repeater.tool`), Expand
//! (`object.repeat.expand`) and Release (`object.repeat.release`). With no Repeater selected the
//! panel shows how to make one.

use craft::behavior::IconId;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Bracket, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::LengthUnits;
use craft::ui::text::{NumberField, link_toggle};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::MIN_FIXED_SEGMENT_GAP;

use super::attributes::side_name;
use super::selection_len;
use super::transform::turned_flip_icons;
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;

pub const ID: &str = "repeater";

/// The Grid layout's flips: (options key, label, whether the flip is horizontal). The copies flip
/// along the grid's axes. Each button shows the icon of the page axis nearest that flip for the
/// grid's Angle ([`turned_flip_icons`]), as the Transform panel's flip buttons do for a turned selection.
pub(crate) const FLIPS: [(&str, &str, bool); 4] = [
    ("flipRowsHorizontal", "Flip Alternate Rows Horizontally", true),
    ("flipRowsVertical", "Flip Alternate Rows Vertically", false),
    ("flipColumnsHorizontal", "Flip Alternate Columns Horizontally", true),
    ("flipColumnsVertical", "Flip Alternate Columns Vertically", false),
];

/// The icon of the flip button that is `horizontal` (or vertical) for a grid turned by `angle` degrees.
fn flip_icon(horizontal: bool, angle: f64) -> &'static str {
    let [h, v] = turned_flip_icons(angle);
    if horizontal { h } else { v }
}

#[cfg(test)]
thread_local! { static SELECTED_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
thread_local! {
    /// The (options key, icon) of each flip button the panel showed.
    static SHOWN_FLIP_ICONS: std::cell::RefCell<Vec<(&'static str, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The first selected Repeater's options as `object.repeater.info` reports them.
fn selected(app: &mut VectorcraftApp) -> Option<Value> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision, st.selection.clone());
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
    let value = app.session.execute("object.repeater.info", &json!({})).ok()?["repeaters"].as_array()?.first().cloned();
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
fn row(ui: &mut Ui, label: &str, mut body: impl FnMut(&mut Ui, &str)) {
    let name = side_name(label);
    Field::new(name.clone()).show(ui, |ui, _| body(ui, &name));
}

/// A percentage or angle field: the number committed this pass.
fn number(ui: &mut Ui, name: &str, value: f64, unit: &'static str, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    NumberField::new(name.to_owned(), Bind::given(Some(value))).unit(unit).range(range).show(ui).events.committed().copied().flatten()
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
    let distance_fields = [
        ("shift", tl!("Shift:"), mode == "distance" && !sunflower, -1e6..=1e6),
        ("spacing", tl!("Spacing:"), (mode == "distance" || sunflower) && value("fixedCount") == 0.0, 0.001..=1e6),
        ("gap", tl!("Gap:"), !along && !radial, min_gap..=1e6),
        ("amplitude", tl!("Amplitude:"), wave, 0.0..=1e6),
    ];
    // A Gap typed in the same pass as a Fixed Segment Gap click is committed first.
    let mut typed_gap = None;
    for (key, heading, show, range) in distance_fields {
        if show {
            row(ui, heading, |ui, name| {
                let out = NumberField::length(name.to_owned(), Bind::given(Some(value(key))), lengths).range(range.clone()).show(ui);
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
    for (key, heading, show, max) in [
        ("fixedCount", tl!("Fixed Count (0 = Auto):"), mode == "distance" || sunflower, 10_000.0),
        ("fixedStripes", tl!("Fixed Stripes (0 = Auto):"), layout == "offsetPath", 1024.0),
        ("fixedSegments", tl!("Fixed Segments (0 = Auto):"), wave, 1024.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, value(key), "", 0.0..=max) {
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
    for (key, heading, show) in [
        ("rotateByPath", tl!("Rotate by Path"), true),
        ("scaledPath", tl!("Scaled Path"), !radial && !wave && (!along || shape != "default")),
        ("proportionalScaling", tl!("Proportional Scaling"), !radial && !wave && matches!(shape, "ellipse" | "rectangle")),
        ("fixedSegmentGap", tl!("Fixed Segment Gap"), wave || (radial && !sunflower && !matches!(layout, "shapes" | "swirlingLines"))),
    ] {
        if show {
            let check = Checkbox::new(Bind::given(options[key] == true)).label(heading).id_salt(key).show(ui);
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
    for (key, heading, show, unit, range) in [
        ("ringShift", tl!("Ring Shift:"), rings, "°", -360.0..=360.0),
        ("innerTurns", tl!("Inner Turns:"), offset, "", 0.0..=1000.0),
        ("decay", tl!("Decay:"), polygonal || offset || layout == "spiral", "", -4.0..=4.0),
        ("bending", tl!("Bending:"), polygonal && options["sideShape"] == "curved", "%", -100.0..=100.0),
        ("spinning", tl!("Spinning:"), polygonal, "°", -360.0..=360.0),
        ("corner", tl!("Corner:"), polygonal, "%", 0.0..=50.0),
        ("twirl", tl!("Twirl:"), swirling, "°", -23040.0..=23040.0),
        ("stretch", tl!("Stretch:"), swirling, "", -4.0..=4.0),
        ("density", tl!("Density:"), sunflower, "", 0.125..=8.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, value(key), unit, range.clone()) {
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
                            let keep = linked || out.submit_mods.cmd;
                            if let Some(v) = out.events.committed().copied().flatten() {
                                edits.push(if keep && ratio.is_finite() { json!({ key: v, other: v * ratio }) } else { json!({ key: v }) });
                            }
                        });
                    }
                });
                link = link_toggle(tl!("Constrain Width and Height Proportions"), Bind::given(linked)).show(ui).value().copied();
            });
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
            Row::new().show(ui, |ui, _| {
                for (key, label, horizontal) in FLIPS {
                    let label = tl!(label);
                    let icon = flip_icon(horizontal, num("angle"));
                    #[cfg(test)]
                    SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().push((key, icon)));
                    let out = ToggleButton::new(label, Bind::given(flag(key))).icon(IconId::new(icon)).icon_only().tooltip(label).show(ui);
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
                if let Some(id) = template
                    && Button::new(tl!("Use Selected Template Group")).show(ui).clicked()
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
            if layout != "alongPath" || r["pathOptions"]["shape"] != "default" {
                row(ui, tl!("Rotation:"), |ui, name| {
                    edits.extend(number(ui, name, num("angle"), "°", -360.0..=360.0).map(|v| json!({ "angle": v })));
                });
            }
        }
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
        if r["scaling"] == "backdropContent" {
            for (key, heading) in [("scaleMin", tl!("Scale Min:")), ("scaleMax", tl!("Scale Max:"))] {
                row(ui, heading, |ui, name| {
                    edits.extend(number(ui, name, num(key), "%", 0.0..=1000.0).map(|v| json!({ key: v })));
                });
            }
        }
        let rotate = flag("rotateByTone");
        let out = Checkbox::new(Bind::given(rotate)).label(tl!("Rotate by Tone")).show(ui);
        edits.extend(out.events.committed().map(|on| json!({ "rotateByTone": on })));
        if rotate {
            row(ui, tl!("Tone Rotation:"), |ui, name| {
                edits.extend(number(ui, name, num("toneRotation"), "°", -360.0..=360.0).map(|v| json!({ "toneRotation": v })));
            });
        }
        let copies = r["copies"].as_u64().unwrap_or(0);
        Text::new(if copies == 1 { tl!("1 copy").to_owned() } else { format!("{copies} {}", tl!("copies")) }).shade(Shade::Muted).show(ui);
        Divider::horizontal().show(ui);
        Row::new().show(ui, |ui, _| {
            for (label, id) in
                [(tl!("Options…"), "object.repeat.options"), (tl!("Expand"), "object.repeat.expand"), (tl!("Release"), "object.repeat.release")]
            {
                if Button::new(label).show(ui).clicked() {
                    run = Some(id);
                }
            }
        });
    });
    for mut patch in edits {
        patch["ids"] = json!([r["id"]]);
        command(app, "object.repeater.options", patch);
    }
    if let Some(on) = link {
        super::transform::set_pref(app, "constrainProportions", on);
    }
    match run {
        Some("object.repeat.options") => {
            crate::menus::invoke(app, "object.repeat.options", json!({}));
        }
        Some(id) => command(app, id, json!({"ids": [r["id"]]})),
        None => {}
    }
}

/// No Repeater selected: how to make one.
fn idle(app: &mut VectorcraftApp, ui: &mut Ui) {
    Text::new(tl!(
        "Select the shapes to repeat and a path for them to fill, then click Make. Or select the shapes, choose the Repeater tool and click the path."
    ))
    .shade(Shade::Muted)
    .show(ui);
    let can_make = app.session.active().is_some() && selection_len(app) >= 2;
    let tool = app.session.active().is_some();
    let template = selected_template(app).filter(|_| selection_len(app) >= 3);
    let mut run = None;
    Row::new().show(ui, |ui, _| {
        if Button::new(tl!("Make")).enabled(can_make).show(ui).clicked() {
            run = Some(("object.repeater.make", json!({})));
        }
        if Button::new(tl!("Repeater Tool")).enabled(tool).show(ui).clicked() {
            run = Some(("object.repeater.tool", json!({})));
        }
        if let Some(id) = template
            && Button::new(tl!("Make Template Repeater")).show(ui).clicked()
        {
            run = Some(("object.repeater.make", json!({ "geometry": "template", "templateId": id })));
        }
    });
    if let Some((id, params)) = run {
        command(app, id, params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    /// A panel over a non-square source and a 100 point boundary made into a Repeater.
    fn panel() -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        Panel::new(app, show)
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

    /// Each flip button shows the icon of the page axis nearest the mirror its copies get: upright,
    /// a horizontal flip mirrors alternate copies left to right; on a grid turned nearer a quarter
    /// turn than upright, its mirror line is nearer horizontal, and the icons swap.
    #[test]
    fn each_flip_button_shows_the_mirror_its_copies_make() {
        use craft_geom::{FillRule, Rect, shapes};
        use vectorcraft_doc::repeater::repeater_transforms;
        for angle in [0.0, 30.0, 90.0, -60.0] {
            for (key, label, _) in FLIPS {
                let mut panel = panel();
                panel.app().run("object.repeater.options", json!({ "angle": angle })).unwrap();
                panel.frame();
                panel.click(label);
                assert_eq!(option(&panel, key), json!(true), "{label} at {angle}°");
                let source = Rect::new(0.0, 0.0, 20.0, 10.0);
                let grid = vectorcraft_doc::repeater::RepeaterGrid { clipped: false, ..grid(&panel) };
                let boundary = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)).to_bezpath();
                let mirrors: Vec<&str> = repeater_transforms(&grid, source, &boundary, FillRule::NonZero)
                    .iter()
                    .filter(|m| m.determinant() < 0.0)
                    // The icon set names its flip icons for the mirror line.
                    .map(|m| if m.as_coeffs()[0] < 0.0 { "flip-vertical-2" } else { "flip-horizontal-2" })
                    .collect();
                SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
                panel.frame();
                let shown = SHOWN_FLIP_ICONS.with(|shown| shown.borrow().clone());
                let icon = shown.iter().find(|(k, _)| *k == key).map(|(_, icon)| *icon).unwrap();
                assert!(!mirrors.is_empty(), "{label} at {angle}° mirrors some copies");
                assert!(mirrors.iter().all(|m| *m == icon), "{label} at {angle}° shows {icon} but mirrors {mirrors:?}");
            }
        }
    }

    /// Typing a quarter turn into Angle swaps the four flip buttons' icons on the panel already shown.
    #[test]
    fn the_flip_icons_follow_an_angle_typed_into_the_panel() {
        let mut panel = panel();
        SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
        panel.frame();
        SHOWN_FLIP_ICONS.with(|shown| {
            let shown = shown.borrow();
            assert!(shown.contains(&("flipRowsHorizontal", "flip-vertical-2")));
            assert!(shown.contains(&("flipColumnsHorizontal", "flip-vertical-2")));
            assert!(shown.contains(&("flipRowsVertical", "flip-horizontal-2")));
            assert!(shown.contains(&("flipColumnsVertical", "flip-horizontal-2")));
        });

        panel.type_into("Angle", "90");
        assert_eq!(option(&panel, "angle"), json!(90.0));
        SHOWN_FLIP_ICONS.with(|shown| shown.borrow_mut().clear());
        panel.frame();
        SHOWN_FLIP_ICONS.with(|shown| {
            let shown = shown.borrow();
            assert!(shown.contains(&("flipRowsHorizontal", "flip-horizontal-2")));
            assert!(shown.contains(&("flipColumnsHorizontal", "flip-horizontal-2")));
            assert!(shown.contains(&("flipRowsVertical", "flip-vertical-2")));
            assert!(shown.contains(&("flipColumnsVertical", "flip-vertical-2")));
        });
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
