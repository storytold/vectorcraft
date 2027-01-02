//! Path Precision Tools in the interface: its submenu (Object › Plug-ins › Path Precision Tools),
//! which selects its tools, opens its panels and runs Split / Add Points at Crossings, Set Corners… ([`set_corners`]), Divide into
//! Dashes ([`dashes`]), Expand Dashes into Paths, Convert to Parametric Shape, Tangent Circle… ([`tangent_circle`]), Common Tangents… (the tangent lines, or circles connected along them, [`tangents`]), Add Bounding Rectangle…, Add Bounding Circle…, Add Inscribed Circle and Measure Closest Distance; the Anchor Inspector panel (the selected
//! anchor's position and handles as numbers, the add-on's anchor edits, the Corner Tool's values,
//! [`corner`], and the Shared Edge Merge Tool's, [`shared_edge`]); the Parametric Shape panel
//! ([`shape`]); its tools' options dialog (a double-click on the tool); and the Tangent Circle Tool's radius dialog
//! ([`tangent_circle_radius`]). Everything acts through `addon.pathtools.*` and `tool.setOption`, except that the radius
//! dialog draws its circle with `shape.circleThroughPoints`. Canceling an Anchor Inspector field edit restores its
//! opening value: an anchor edit is one undo step that the cancel takes back.

pub mod corner;
pub mod dashes;
pub mod parallel_offset;
pub mod set_corners;
pub mod shape;
pub mod shared_edge;
pub mod tangent_circle;
pub mod tangent_circle_radius;
pub mod tangents;

use craft::behavior::{ColumnWidth, EditEvents};
use craft::menu::Node;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, FieldLayout, Props as _, Scroll, Show as _, ShowContainer as _, clicked};
use craft::ui::display::{Divider, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use craft::ui::value_drag::SliderScale;
use craft_geom::Point;
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_tools::addons::tangent_circle as tangent_circle_tool;
use vectorcraft_tools::addons::{anchor_eraser, extend_path, measure_inspect, parametric_shape, slide_anchor, trim};
use vectorcraft_ui_dialogs::range_note::note_range;

use crate::canvas::rulers::general_lengths;
use crate::dialogs::host::open_held;
use crate::dialogs::tool_options::{ToolRows, default_options};
use crate::edits::{EditPath, apply_event};
use crate::field_grid::{NARROW_PANEL, controls_line};
use crate::menus::{Sep, c, cp};
use crate::panels::empty_state;
use crate::panels::properties::report_range;
use crate::panels::transform::selection_target;
use crate::{VectorcraftApp, fields};

/// The Anchor Inspector panel's id (`window.panel {panel: "anchorInspector"}`).
pub const ID: &str = "anchorInspector";
/// The tools' options dialog.
pub const KIND: &str = "pathToolOptions";
/// Common Tangents' command, whose menu item opens its dialog ([`tangents`]).
pub const COMMON_TANGENTS: &str = "addon.pathtools.commonTangents";
/// The kinds of tangent Common Tangents' `tangents` picks, and their labels.
pub const TANGENT_KINDS: &[(&str, &str)] = &[("All", "all"), ("External", "external"), ("Internal", "internal")];
/// Add Bounding Rectangle's and Add Bounding Circle's commands, whose menu items open the command
/// dialog (Offset, One per Object) with a Preview.
pub const BOUNDING_RECTANGLE: &str = "addon.pathtools.boundingRectangle";
pub const BOUNDING_CIRCLE: &str = "addon.pathtools.boundingCircle";
/// Add Inscribed Circle's command, whose menu item runs it with no dialog.
pub const INSCRIBED_CIRCLE: &str = "addon.pathtools.inscribedCircle";
/// Measure Closest Distance's command, whose menu item runs it with no dialog: the Measure & Inspect
/// tool shows the gap between the two selected paths.
pub const CLOSEST_DISTANCE: &str = "addon.pathtools.closestDistance";
pub const CENTERLINE: &str = "addon.pathtools.centerline";
/// The close modes, as `addon.pathtools.close` names them, and their labels.
const CLOSE_MODES: [(&str, &str); 3] = [("handles", "Keep Handles"), ("straight", "Straight"), ("smooth", "Smooth")];
/// The Anchor Inspector's anchor edits: X and Y, and each handle's length and angle, label and field side by side.
const COLUMNS: [ColumnWidth; 4] = [ColumnWidth::Content, ColumnWidth::fill(1.0), ColumnWidth::Content, ColumnWidth::fill(1.0)];
/// The buttons that run an add-on command on the selection, as (label, command).
const ACTIONS: [(&str, &str); 4] = [
    ("Make Smooth", "addon.pathtools.smooth"),
    ("Make Corner", "addon.pathtools.corner"),
    ("Equalize Handles", "addon.pathtools.equalize"),
    ("Remove Points, Keep Shape", "addon.pathtools.removeKeepShape"),
];
/// The Extend Path tool's modes, as (value, label).
pub(crate) const EXTEND_MODES: [(&str, &str); 3] = [("straight", "Straight"), ("bezier", "Stretch Curve"), ("arc", "Arc")];

/// The Anchor Inspector panel's run-only state.
pub(crate) struct Inspector {
    /// How many points Add Points puts on each segment.
    pub points_per_segment: u32,
    /// The In and Out Angle fields' last typed values while their edits run; each field shows its handle's angle in
    /// that value's turn, so `200` stays `200` rather than `-160`.
    pub angles: [Option<f64>; 2],
}

impl Default for Inspector {
    fn default() -> Self {
        Inspector { points_per_segment: 1, angles: [None; 2] }
    }
}

/// `degrees` moved by whole turns to lie nearest `near`; unchanged with no `near`.
fn in_turn_of(degrees: f64, near: Option<f64>) -> f64 {
    near.map_or(degrees, |near| degrees + 360.0 * ((near - degrees) / 360.0).round())
}

/// The first selected anchor as the panel shows it: positions less the ruler origin, handles as length and angle.
pub(crate) struct AnchorReadout {
    pub x: f64,
    pub y: f64,
    /// The In and Out handles' lengths; 0 for a handle that is not there.
    pub lengths: [f64; 2],
    /// The In and Out handles' directions in degrees; none for a handle that is not there.
    pub angles: [Option<f64>; 2],
}

/// What the Anchor Inspector shows: how many anchors are selected and the first one.
pub(crate) struct Readout {
    pub count: usize,
    pub anchor: Option<AnchorReadout>,
}

/// Object › Plug-ins › Path Precision Tools.
pub fn menu() -> Vec<Node> {
    let tool = |label, id: &str| cp(label, "tool.select", json!({ "tool": id }));
    vec![
        tool("Anchor Eraser Brush", anchor_eraser::ID),
        tool("Extend Path Tool", extend_path::ID),
        tool("Measure & Inspect Tool", measure_inspect::ID),
        tool("Parametric Shape Tool", parametric_shape::ID),
        cp("Corner Tool", corner::COMMAND, json!({})),
        c("Set Corners…", set_corners::COMMAND),
        tool("Slide Anchor Along Path", slide_anchor::ID),
        cp("Shared Edge Merge Tool", shared_edge::COMMAND, json!({})),
        tool("Tangent Circle Tool", tangent_circle_tool::ID),
        cp("Parallel Offset Tool", parallel_offset::TOOL_COMMAND, json!({})),
        tool("Trim at Crossings Tool", trim::ID),
        Sep,
        cp("Anchor Inspector", "window.panel", json!({ "panel": ID })),
        cp("Parametric Shape", "window.panel", json!({ "panel": shape::ID })),
        cp("Parallel Offset", "window.panel", json!({ "panel": parallel_offset::ID })),
        Sep,
        cp("Add Points at Crossings", "addon.pathtools.crossings", json!({})),
        cp("Split at Crossings", "addon.pathtools.crossings", json!({ "cut": true })),
        c("Divide into Dashes…", dashes::COMMAND),
        cp("Expand Dashes into Paths", "addon.pathtools.expandDashes", json!({})),
        cp("Convert to Parametric Shape", "addon.pathtools.shape.convert", json!({})),
        c("Tangent Circle…", tangent_circle::COMMAND),
        c("Common Tangents…", COMMON_TANGENTS),
        cp("Add Bounding Rectangle…", BOUNDING_RECTANGLE, json!({ "offset": 0, "each": false })),
        cp("Add Bounding Circle…", BOUNDING_CIRCLE, json!({ "offset": 0, "each": false })),
        cp("Add Inscribed Circle", INSCRIBED_CIRCLE, json!({})),
        cp("Measure Closest Distance", CLOSEST_DISTANCE, json!({})),
        cp("Centerline…", CENTERLINE, json!({ "tolerance": 0.5, "minimumBranchLength": 1.0, "keepOriginal": false, "variableWidth": false })),
    ]
}

/// Clears held tool shortcuts and shows the gap's length and angle in the status bar, which screen
/// readers read. The length is in the document's units.
pub(crate) fn report_closest_distance(app: &mut VectorcraftApp, reply: &Value) {
    app.held_tool.clear();
    if let (Some(distance), Some(angle)) = (reply["distance"].as_f64(), reply["angle"].as_f64()) {
        let distance = app.session.general_unit().readout(distance);
        app.status(format!("Closest distance: {distance}, angle: {angle:.1}°"));
    }
}

/// The first direct-selected anchor (path, subpath, anchor) and how many are selected.
fn first_anchor(app: &VectorcraftApp) -> Option<(craft_geom::Anchor, usize)> {
    let st = app.session.active()?;
    let count = st.selection.anchors.values().map(|a| a.len()).sum();
    let (id, set) = st.selection.anchors.iter().find(|(_, a)| !a.is_empty())?;
    let (si, ai) = set.first()?;
    let a = st.doc.node(*id)?.path_data()?.subpaths.get(*si)?.anchors.get(*ai)?;
    Some((*a, count))
}

/// A handle's (length, direction in degrees counter-clockwise on the page); `None` for none.
fn polar(p: Point, h: Point) -> Option<(f64, f64)> {
    let v = h - p;
    (v.hypot() > 1e-9).then(|| (v.hypot(), (-v.y).atan2(v.x).to_degrees() + 0.0))
}

/// What the Anchor Inspector shows for the selection.
pub(crate) fn readout(app: &VectorcraftApp) -> Readout {
    let Some((a, count)) = first_anchor(app) else {
        return Readout { count: 0, anchor: None };
    };
    let origin = app.ruler_origin();
    let handles = [a.h_in, a.h_out].map(|h| polar(a.p, h));
    let anchor = AnchorReadout {
        x: a.p.x - origin.x,
        y: a.p.y - origin.y,
        lengths: handles.map(|h| h.map_or(0.0, |h| h.0)),
        angles: handles.map(|h| h.map(|h| h.1)),
    };
    Readout { count, anchor: Some(anchor) }
}

fn run(app: &mut VectorcraftApp, id: &str, p: Value) {
    if let Err(e) = app.run(id, p) {
        app.status(e);
    }
}

/// What a number field changed this pass, if it did and left a number.
pub(super) fn typed(value: Option<&Option<f64>>) -> Option<f64> {
    value.copied().flatten()
}

/// A labelled row of a panel section: `field` draws the control and returns what it edited this pass.
pub(super) fn row<R>(ui: &mut Ui, label: &'static str, salt: &'static str, mut field: impl FnMut(&mut Ui) -> Option<R>) -> Option<R> {
    Field::new(tl!(label)).id_salt(salt).show(ui, |ui, _| field(ui)).inner.flatten()
}

/// A place of a [`halves`](crate::field_grid::halves) grid: the label above the control that `field` draws. → what the
/// control edited this pass.
pub(super) fn place<R>(ui: &mut Ui, label: &'static str, salt: &'static str, mut field: impl FnMut(&mut Ui) -> Option<R>) -> Option<R> {
    Field::new(tl!(label)).layout(FieldLayout::Above).id_salt(salt).show(ui, |ui, _| field(ui)).inner.flatten()
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        empty_state(ui, "dc-anchor-smooth", tl!("No document"), tl!("Open a document to edit its anchor points."));
        return;
    }
    Stack::new().label(tl!("Anchor Inspector")).fill().scroll(Scroll::vertical()).show(ui, |ui, _| show_inspector(app, ui));
}

fn show_inspector(app: &mut VectorcraftApp, ui: &mut Ui) {
    let readout = readout(app);
    let anchor = readout.anchor.as_ref();
    let selected = app.session.active().is_some_and(|st| !st.selection.is_empty());
    let lengths = general_lengths(app);
    let origin = app.ruler_origin();
    let mut points = app.addon_panels.inspector.points_per_segment;
    // Each anchor field's edits this pass, as the `addon.pathtools.setAnchor` params they send.
    let mut edits: Vec<EditEvents<Option<Value>>> = Vec::new();
    let mut action: Option<(&str, Value)> = None;
    let mut range = None;
    match anchor {
        Some(_) => Text::new(crate::i18n::fmt(tl!("Anchors selected: {count}"), &[("count", &readout.count.to_string())])).show(ui),
        None => Text::new(tl!("Direct-select anchor points to edit them.")).show(ui),
    };
    let enabled = anchor.is_some();
    // An anchor field drops an unfinished value when other anchors are selected.
    let target = selection_target(app);
    // A cleared field sends no params, and its gesture still begins and ends.
    let length = |ui: &mut Ui, salt: &'static str, field: NumberField<'static>, to: &dyn Fn(f64) -> Value| {
        field.id_salt(salt).enabled(enabled).edit_target(target).show(ui).edit.events.map(|v| v.map(to))
    };
    let mut typed_angles = app.addon_panels.inspector.angles;
    let angle = |ui: &mut Ui, name: String, salt: &'static str, v: Option<f64>| {
        let field = NumberField::new(name, Bind::given(v)).keeps_name(true).unit_kind(UnitKind::Degrees).fixed_decimals(1);
        // test-lint: allow dropped-range the field has no range
        field.id_salt(salt).enabled(enabled).edit_target(target).show(ui).edit.events
    };
    // The grid takes the panel's width: sized by its content, it can widen the rows after it past the panel's edge.
    let columns = if ui.available_width() < NARROW_PANEL { 2 } else { 4 };
    let _ = Grid::new(&COLUMNS[..columns]).fill_width().show(ui, |ui, _| {
        for (label, key, v, o) in [("X", "x", anchor.map(|a| a.x), origin.x), ("Y", "y", anchor.map(|a| a.y), origin.y)] {
            Text::new(tl!(label)).show(ui);
            edits.push(length(ui, key, NumberField::length(tl!(label), Bind::given(v), lengths), &|v| json!({ key: v + o })));
        }
        for (label, side, i, context) in [("In", "in", 0, tl!("Incoming handle")), ("Out", "out", 1, tl!("Outgoing handle"))] {
            Text::new(tl!(label)).show(ui);
            // A handle's length is a size: `50%` is half of it.
            let length_name = format!("{} {context}", crate::i18n::colon(tl!("Length")));
            let len = fields::size_field(ui, length_name, anchor.map(|a| a.lengths[i]), lengths).keeps_name(true);
            edits.push(length(ui, if i == 0 { "in-length" } else { "out-length" }, len, &|v| json!({ format!("{side}Length"): v })));
            Text::new(tl!("Angle")).show(ui);
            let shown = anchor.and_then(|a| a.angles[i]).map(|v| in_turn_of(v, typed_angles[i]));
            let angle_name = format!("{} {context}", crate::i18n::colon(tl!("Angle")));
            let events = angle(ui, angle_name, if i == 0 { "in-angle" } else { "out-angle" }, shown);
            typed_angles[i] = if events.ended().is_some() { None } else { events.value().copied().flatten().or(typed_angles[i]) };
            edits.push(events.map(|v| v.map(|v| json!({ format!("{side}Angle"): v }))));
        }
    });
    Divider::horizontal().show(ui);
    controls_line(ui, "anchor-actions", |ui| {
        for (label, id) in ACTIONS {
            if clicked(&Button::new(tl!(label)).enabled(selected).show(ui)) {
                action = Some((id, json!({})));
            }
        }
    });
    let _ = Row::new().fill_width().show(ui, |ui, _| {
        if clicked(&Button::new(tl!("Add Points")).enabled(selected).show(ui)) {
            action = Some(("addon.pathtools.addPoints", json!({ "count": f64::from(points) })));
        }
        let field = NumberField::new(tl!("Points per segment"), Bind::given(Some(f64::from(points)))).range(1.0..=100.0).fixed_decimals(0);
        // The value the field holds after its events: a cancel's is the opening value.
        let out = field.id_salt("points-per-segment").enabled(selected).show(ui);
        note_range(ui, out.out_of_range.as_ref(), &mut range);
        if let Some(v) = typed(out.edit.events.landed()) {
            points = v as u32;
        }
    });
    // The label above and the three ways under it: beside the label they overflow a narrow dock. Each button keeps its
    // label's width, and a button the line has no room for goes to the next line.
    Text::new(tl!("Close Path:")).show(ui);
    let _ = Row::new().wrap(true).show(ui, |ui, _| {
        for (mode, label) in CLOSE_MODES {
            if clicked(&Button::new(tl!(label)).enabled(selected).show(ui)) {
                action = Some(("addon.pathtools.close", json!({ "mode": mode })));
            }
        }
    });
    report_range(app, range);
    app.addon_panels.inspector.points_per_segment = points;
    app.addon_panels.inspector.angles = typed_angles;
    // One undo step per gesture; a cancel reverts it.
    for event in edits.iter().flatten() {
        apply_event(app, event, &EditPath::Scope, &mut |app, p: &Option<Value>, _| {
            if let Some(p) = p {
                run(app, "addon.pathtools.setAnchor", p.clone());
            }
        });
    }
    if let Some((id, p)) = action {
        run(app, id, p);
    }
    Divider::horizontal().show(ui);
    corner::section(app, ui);
    Divider::horizontal().show(ui);
    shared_edge::section(app, ui);
}

// ---------- the tools' options ----------

/// Tools whose options the dialog edits.
pub fn has_options(tool: &str) -> bool {
    [anchor_eraser::ID, extend_path::ID, measure_inspect::ID, tangent_circle_tool::ID, trim::ID].contains(&tool)
}

/// The preference that Curve Normal Divisions in Measure & Inspect Tool Options sets, which is also the row's key. It is
/// not a tool option: the tool's options are its last measurement.
const CURVE_NORMAL_DIVISIONS: &str = "measureCurveNormalDivisions";

/// The dialog's values from a tool's options object.
fn fields_of(options: &Value) -> DialogFields {
    let mut fields = DialogFields::new();
    for (key, value) in options.as_object().into_iter().flatten() {
        match value {
            Value::Bool(on) => fields.set(key.clone(), FieldValue::Bool(*on)),
            Value::Number(n) => {
                if let Some(n) = n.as_f64() {
                    fields.set(key.clone(), FieldValue::Number(n));
                }
            }
            Value::String(text) => fields.set(key.clone(), FieldValue::Text(text.clone())),
            _ => {}
        }
    }
    fields
}

/// The rows of `tool`'s options dialog.
fn options_params(tool: &str, lengths: LengthUnits) -> Vec<Param> {
    if tool == extend_path::ID {
        let modes = EXTEND_MODES.iter().map(|(value, label)| ((*value).to_owned(), tl!(*label).into())).collect();
        return vec![Param::new("mode", tl!("Mode"), ParamKind::choice(modes, Some("straight".into())))];
    }
    if tool == trim::ID {
        return vec![Param::new("join", tl!("Join"), ParamKind::bool(true))];
    }
    if tool == measure_inspect::ID {
        let (lo, hi) = measure_inspect::DIVISIONS_RANGE;
        let kind = ParamKind::int(Some(i64::from(lo)), Some(i64::from(hi)), i64::from(measure_inspect::DIVISIONS));
        return vec![Param::new(CURVE_NORMAL_DIVISIONS, tl!("Curve Normal Divisions"), kind)];
    }
    if tool == tangent_circle_tool::ID {
        let (lo, hi) = tangent_circle_tool::RADIUS_RANGE;
        let kind = ParamKind::number(Some(lo), Some(hi), tangent_circle_tool::RADIUS, 1.0, 2);
        let colors =
            tangent_circle_tool::COLORS.iter().zip(TANGENT_CIRCLE_COLORS).map(|((name, _), label)| ((*name).to_owned(), tl!(label).into())).collect();
        let (snap_lo, snap_hi) = tangent_circle_tool::SNAP_RANGE;
        let snap = ParamKind::number(Some(snap_lo), Some(snap_hi), tangent_circle_tool::SNAP_PX, 1.0, 2);
        return vec![
            Param::new("radius", tl!("Radius"), kind).length(lengths),
            Param::new("addPoints", tl!(tangent_circle_tool::ADD_POINTS), ParamKind::bool(false)),
            Param::new("center", tl!("Circle Center"), ParamKind::bool(true)),
            Param::new("radii", tl!("Circle Radii Lines"), ParamKind::bool(true)).beside_previous(),
            Param::new("color", tl!("Color"), ParamKind::choice(colors, Some("red".into()))),
            Param::new("snapTolerance", tl!("Snap Tolerance"), snap).unit(UnitKind::Pixels),
            Param::new("snapWithoutGuides", tl!("Snap When Smart Guides Are Off"), ParamKind::bool(true)),
            Param::new("askRadius", tl!("Ask For Circle Radius"), ParamKind::bool(false)),
            Param::new("autoUpdateDefault", tl!("Auto-Update Default"), ParamKind::bool(false)).beside_previous(),
        ];
    }
    let (size, tolerance) = (anchor_eraser::SIZE_RANGE, anchor_eraser::TOLERANCE_RANGE);
    vec![
        Param::new("size", tl!("Size"), ParamKind::range(size.0, size.1, anchor_eraser::SIZE, SliderScale::Linear)).unit(UnitKind::Pixels),
        Param::new("tolerance", tl!("Tolerance"), ParamKind::range(tolerance.0, tolerance.1, anchor_eraser::TOLERANCE, SliderScale::Linear)),
        Param::new("pressure", tl!("Pressure"), ParamKind::bool(false)),
    ]
}

/// The labels of the Tangent Circle tool's colors ([`tangent_circle_tool::COLORS`]), in its order.
const TANGENT_CIRCLE_COLORS: [&str; 6] = ["Red", "Blue", "Magenta", "Green", "Black", "Gray"];

/// The values the options dialog of `tool` opens with.
fn options_fields(app: &VectorcraftApp, tool: &str) -> DialogFields {
    if tool != measure_inspect::ID {
        return fields_of(&app.session.tool_options_of(tool));
    }
    let (lo, hi) = measure_inspect::DIVISIONS_RANGE;
    let mut fields = DialogFields::new();
    // The number the tool draws with: a saved one outside the range is held to it there too.
    fields.set(CURVE_NORMAL_DIVISIONS, FieldValue::Int(i64::from(app.session.prefs.measure_curve_normal_divisions.clamp(lo, hi))));
    fields
}

/// The values Reset gives the `params` rows of the options dialog of `tool`.
fn default_fields(tool: &str, params: &[Param]) -> DialogFields {
    if tool == measure_inspect::ID {
        return DialogFields::from_pairs([(CURVE_NORMAL_DIVISIONS, FieldValue::Int(i64::from(measure_inspect::DIVISIONS)))]);
    }
    let defaults = fields_of(&default_options(tool));
    let mut fields = DialogFields::new();
    for (key, value) in defaults.iter().filter(|(key, _)| params.iter().any(|row| row.key == *key)) {
        fields.set(key, value.clone());
    }
    fields
}

/// OK of Measure & Inspect Tool Options: stores the number of divisions unless it is the stored one. `prefs.set` refuses
/// a value outside the range.
fn set_curve_normal_divisions(app: &mut VectorcraftApp, fields: &DialogFields) -> Result<(), String> {
    let value = json!(fields.get(CURVE_NORMAL_DIVISIONS));
    if value == json!(app.session.prefs.measure_curve_normal_divisions) {
        return Ok(());
    }
    app.run("prefs.set", json!({ "key": CURVE_NORMAL_DIVISIONS, "value": value })).map(|_| ())
}

/// The option rows of add-on tool `tool` with their current values.
pub(crate) fn rows(app: &VectorcraftApp, tool: &str) -> ToolRows {
    let save = if tool == measure_inspect::ID { save_curve_normal_divisions } else { crate::dialogs::tool_options::set_options };
    ToolRows::new(options_params(tool, general_lengths(app)), options_fields(app, tool), save)
}

/// Stores the number of divisions in `values`, a preference that `prefs.set` sets.
fn save_curve_normal_divisions(app: &mut vectorcraft_ui_dialogs::VectorcraftApp, _: &str, mut values: Map<String, Value>) -> Result<(), String> {
    let Some(value) = values.remove(CURVE_NORMAL_DIVISIONS) else { return Ok(()) };
    app.run("prefs.set", json!({ "key": CURVE_NORMAL_DIVISIONS, "value": value })).map(|_| ())
}

/// Open the options of add-on tool `tool` with its current values. OK sets them; when one is refused, the dialog
/// stays open with the reason. Reset puts the defaults in the fields.
pub fn open_options(app: &mut VectorcraftApp, tool: &str) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let title = crate::dialogs::tool_options::title(tool);
    let ToolRows { params, fields, .. } = rows(app, tool);
    let defaults = default_fields(tool, &params);
    let tool = tool.to_owned();
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, Label::from(title.clone()), params.clone()).values(Bind::bound(fields)).reset_to(defaults.clone()).reset_button(true)
    });
    open_held(app, dialog, move |app, answer| {
        if tool == measure_inspect::ID {
            return set_curve_normal_divisions(app, &answer.fields);
        }
        let values: Map<String, Value> = answer.fields.iter().filter_map(|(k, v)| Some((k.to_owned(), serde_json::to_value(v).ok()?))).collect();
        app.run("tool.setOption", json!({ "tool": tool, "values": values })).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(json!({ "dialog": KIND }))
}

#[cfg(test)]
mod tests;
