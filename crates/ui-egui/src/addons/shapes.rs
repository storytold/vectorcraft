//! The 3D Box and customizable shapes add-on in the interface: its submenu (Object › Plug-ins ›
//! 3D Box), which selects the 3D Box tool, and the context-sensitive Control bar options shown
//! when a shape tool (`rectangle`, `roundedRectangle`, `ellipse`, `polygon`, `star`, `spiral`,
//! `box3d`) is active, or when live shapes of one kind are selected with the Selection tool. Canceling a
//! numeric edit restores its future-tool options, including coupled scalar and per-corner radii; a retired
//! edit cannot restore options into a different tool.

mod values;

use std::ops::RangeInclusive;

use craft::behavior::{CancelReason, EditEvent, GestureId, IconId, Mixed, NumberCodec};
use craft::menu::Node;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, EditResponse, Entry, Props as _, Show as _, ShowContainer as _, SideLabel};
use craft::ui::display::Divider;
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::runtime::env::{Env, LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use egui::{IdSalt, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_tools::addons::box3d::{self, CustomShape, DEFAULT_CUT, spans_full_turn};
use vectorcraft_tools::shape::MAX_CORNER_RADIUS;

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::chrome::rank;
use crate::edits::{self, EditPath};
use crate::icons::ToolIcons;
use crate::menus::cp;
use crate::panels::properties::range_message;
use crate::panels::transform::{set_pref, shape_edit_target};
use crate::panels::{Live, live_run};

pub(crate) use values::SelectedShapesCache;
use values::{selected_shapes, tool_values};

/// A choice's value, its label and its icon name.
type Choice = (&'static str, &'static str, &'static str);

/// What the shape fields show and set.
struct ShapeFields {
    /// The values by tool option key; null is a value the selected shapes do not share, whose field is blank.
    values: Value,
    /// An edit also sets the active shape tool's options. With the Selection tool it only edits the selected shapes.
    sets_tool: bool,
    /// The field drops an unfinished value when the selection, document, tool, or shape kind changes.
    target: IdSalt,
    /// When a narrow bar leaves the fields out.
    rank: u8,
    /// When it leaves out the shape's main fields ([`Self::rank_of`]).
    main_rank: u8,
}

impl ShapeFields {
    /// The rank of the number field `key`.
    fn rank_of(&self, key: &str) -> u8 {
        match key {
            "rect-r" | "rect-tl" | "rect-tr" | "rect-br" | "rect-bl" => self.main_rank,
            "poly-corners" | "poly-spoke" | "spiral-turns" | "angleX" | "angleY" | "angleZ" => self.main_rank,
            _ => self.rank,
        }
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.values[key].as_f64()
    }

    fn is_on(&self, key: &str) -> bool {
        self.values[key].as_bool().unwrap_or(false)
    }

    /// The four corner radii of a rectangle ([tl, tr, br, bl]).
    fn radii(&self) -> [Option<f64>; 4] {
        std::array::from_fn(|corner| self.values["cornerRadii"][corner].as_f64())
    }

    /// The radius the linked field shows: with a shape tool the first corner's, else the one all four corners have.
    fn linked_radius(&self) -> Option<f64> {
        let [first, rest @ ..] = self.radii();
        let shared = first.is_some_and(|first| rest.iter().all(|r| r.is_some_and(|r| (r - first).abs() <= 1e-9 * first.abs().max(1.0))));
        first.filter(|_| self.sets_tool || shared)
    }
}

pub fn menu() -> Vec<Node> {
    vec![cp("3D Box Tool", "tool.select", json!({"tool": box3d::ID}))]
}

/// Whether `tool` is a shape tool, whose fields [`control_bar`] shows.
pub(crate) fn has_tool_fields(tool: &str) -> bool {
    matches!(tool, "rectangle" | "roundedRectangle" | "ellipse" | "polygon" | "star" | "spiral" | "box3d")
}

/// Draw context-sensitive shape customization controls in the top Control bar when a shape tool is
/// active. Returns `true` when a shape tool is active. Every member is a ranked row, so a narrow bar
/// leaves members out from the reading end, last first.
pub fn control_bar(app: &mut VectorcraftApp, ui: &mut Ui) -> bool {
    let tool = app.session.tool_id().to_string();
    if !has_tool_fields(&tool) {
        return false;
    }
    let opts = app.session.tool_options();
    let active_shape = if tool == "box3d" { opts["shape"].as_str().unwrap_or("box3d").to_string() } else { tool.clone() };
    let selected_custom: Option<CustomShape> = app.session.active().and_then(|st| {
        st.selection.objects.iter().find_map(|&id| st.doc.node(id).and_then(|n| CustomShape::read_for_update(n, active_shape == "spiral")))
    });
    let values = tool_values(&active_shape, &opts, selected_custom.as_ref());
    let target = IdSalt::new((shape_edit_target(app), tool.as_str(), active_shape.as_str(), values["polyIsStar"].as_bool()));
    let fields = ShapeFields { values, sets_tool: true, target, rank: rank::GROUP, main_rank: rank::GROUP };

    divider(ui, rank::GROUP);
    if tool == "box3d" {
        let tools = ToolIcons::of(&app.session.prefs);
        let shapes: [Choice; 6] =
            [("box3d", "3D Box"), ("rectangle", "Rectangle"), ("ellipse", "Ellipse"), ("polygon", "Polygon"), ("star", "Star"), ("spiral", "Spiral")]
                .map(|(id, label)| (id, label, icon_for_shape(id, tools)));
        if let Some(shape) = choice(ui, rank::GROUP, "Shape", &active_shape, &shapes) {
            app.run("tool.setOption", json!({ "key": "shape", "value": shape })).ok();
        }
        divider(ui, rank::GROUP);
    }
    // The tools with live shape widgets: Hide/Show Shape Widgets first, so a narrow bar leaves out
    // the shape's fields before it.
    if vectorcraft_tools::shape::shows_shape_widgets(&tool) {
        // The command is in no menu, so the button names it: Hide, or Show while the widgets are hidden.
        let label = if app.ui.view.shape_widgets { tl!("Hide Shape Widgets") } else { tl!("Show Shape Widgets") };
        let mut clicked = false;
        member(ui, rank::GROUP, |ui| clicked |= Button::new(label.to_string()).show(ui).clicked());
        if clicked {
            crate::menus::invoke(app, "view.shapeWidgets", json!({}));
        }
        divider(ui, rank::GROUP);
    }

    draw_shape_controls(app, ui, &active_shape, &fields)
}

/// The Selection tool's shape fields: those the shape's own tool shows, when every selected object is a live shape of one
/// kind. A value the shapes do not share is blank, and one typed there sets them all in one undo step. The corners of a
/// rectangle share one field while Single Corner Radius is on, as in the Transform panel.
pub(crate) fn selection_control_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(selected) = selected_shapes(app) else { return };
    let mut values = selected.values.clone();
    values.insert("cornerSymmetry".into(), json!(app.session.prefs.single_corner_radius));
    let fields = ShapeFields {
        values: Value::Object(values),
        sets_tool: false,
        target: IdSalt::new((shape_edit_target(app), "selection", selected.kind)),
        rank: rank::SHAPE_DETAIL,
        main_rank: rank::SHAPE,
    };
    // An ellipse has no main field, so its rule leaves with the arc.
    divider(ui, if selected.kind == "ellipse" { rank::SHAPE_DETAIL } else { rank::SHAPE });
    draw_shape_controls(app, ui, selected.kind, &fields);
}

/// The fields of the shape tool or kind `shape`. Returns whether it has any.
fn draw_shape_controls(app: &mut VectorcraftApp, ui: &mut Ui, shape: &str, fields: &ShapeFields) -> bool {
    match shape {
        "ellipse" => draw_ellipse_controls(app, ui, fields),
        "rectangle" | "roundedRectangle" => draw_rectangle_controls(app, ui, fields),
        "polygon" | "star" => draw_polygon_controls(app, ui, fields),
        "spiral" => draw_spiral_controls(app, ui, fields),
        "box3d" => draw_box3d_controls(app, ui, fields),
        _ => return false,
    }
    true
}

/// One member of the group, ranked `rank`: the unit a narrow bar leaves out whole.
fn member(ui: &mut Ui, rank: u8, mut add: impl FnMut(&mut Ui)) {
    Row::new().fit_rank(rank).show(ui, |ui, _| add(ui));
}

/// The rule that starts a group of members ranked `rank`.
fn divider(ui: &mut Ui, rank: u8) {
    member(ui, rank, |ui| {
        Divider::vertical().show(ui);
    });
}

/// The rule before the arc of a shape tool's fields. The selected shapes' fields have none: a narrow bar leaves them out
/// from the end, and a rule after the last one left would stand next to the rule of the group after it.
fn arc_divider(ui: &mut Ui, fields: &ShapeFields) {
    if fields.sets_tool {
        divider(ui, fields.rank);
    }
}

/// The translated `text` as an owned label.
fn tr(text: &str) -> String {
    tl!(text).to_string()
}

/// A member with one icon segment per choice over the current `current`, none of them chosen when it is no choice; the
/// value picked, if any.
fn choice(ui: &mut Ui, rank: u8, caption: &'static str, current: &str, choices: &[Choice]) -> Option<&'static str> {
    let entries: Vec<Entry<&'static str>> =
        choices.iter().map(|&(value, label, icon)| Entry::new(value, tr(label)).icon(IconId::new(icon))).collect();
    let current = choices.iter().map(|c| c.0).find(|&value| value == current).unwrap_or("");
    let mut picked = None;
    member(ui, rank, |ui| {
        picked = Segmented::new(tr(caption), Bind::given(current), &entries).show(ui).value().copied();
    });
    picked
}

/// A member with a two-state icon button named `name`, mixed when the selected shapes differ; the new state when it was
/// clicked.
fn link(ui: &mut Ui, rank: u8, name: &str, on: Mixed<bool>, icon: IconId, on_icon: Option<IconId>) -> Option<bool> {
    let mut flipped = None;
    member(ui, rank, |ui| {
        let mut button = ToggleButton::new(name.to_owned(), Bind::given(on)).icon(icon.clone()).icon_only();
        if let Some(on_icon) = &on_icon {
            button = button.on_icon(on_icon.clone());
        }
        flipped = button.show(ui).value().copied();
    });
    flipped
}

/// A member with the Reset button; whether it was clicked.
fn reset(ui: &mut Ui, rank: u8) -> bool {
    let mut clicked = false;
    member(ui, rank, |ui| clicked = Button::new(tr("Reset")).show(ui).clicks > 0);
    clicked
}

/// The caption of a field without its colon: the form adds it.
fn caption_of(caption: &str) -> String {
    tl!(caption).trim_end_matches(':').to_string()
}

/// A number field of `kind` (none for a plain number) written with `decimals`, within `range` when given. It is blank
/// without a `value`.
fn plain(
    caption: &str,
    value: Option<f64>,
    kind: Option<UnitKind>,
    decimals: usize,
    range: Option<RangeInclusive<f64>>,
    ui: &Ui,
) -> NumberField<'static> {
    let codec = NumberCodec::new(Env::of(ui).units().reader(kind), decimals);
    let mut field = NumberField::new(caption_of(caption), Bind::given(value)).codec(codec);
    if let Some(kind) = kind {
        field = field.unit_kind(kind);
    }
    match range {
        Some(range) => field.range(range),
        None => field,
    }
}

/// A length field keeping points, shown in the user's unit, that is never negative. It is blank without a `value`.
fn length(caption: &str, value: Option<f64>, lengths: LengthUnits) -> NumberField<'static> {
    NumberField::length(caption_of(caption), Bind::given(value), lengths).range(0.0..=f64::MAX)
}

/// A member of `fields` with the number field `field` builds under a scrubbable side label. The row may run the member
/// more than once to measure it, so each run builds the field anew. A committed or scrubbed value goes to
/// `apply` with its phase and the open gesture, so a scrub is one live edit. An emptied field puts back what its edit
/// began with.
fn number(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    fields: &ShapeFields,
    key: &'static str,
    caption: &str,
    field: impl Fn(&Ui) -> NumberField<'static>,
    mut apply: impl FnMut(&mut VectorcraftApp, f64, Live, Option<&ShapeNumberGesture>),
) {
    member(ui, fields.rank_of(key), |ui| {
        let mut range_status = None;
        let mut response: Option<EditResponse<Option<f64>>> = None;
        Field::new(caption_of(caption)).id_salt(("cb-shape", key)).side(SideLabel::new().scrub(true)).show(ui, |ui, _| {
            let out = field(ui).edit_target(fields.target).scrub_by_label().show(ui);
            if let Some(alert) = out.out_of_range.as_ref().or(out.live_out_of_range.as_ref()) {
                range_status = Some(range_message(alert, &Env::of(ui)));
            }
            response = Some(out.edit);
        });
        if let Some(message) = range_status {
            app.status(message);
        }
        if let Some(response) = response {
            shape_number_edits(app, ui.ctx(), fields, key, &response, &mut apply);
        }
    });
}

#[derive(Clone)]
struct ShapeNumberGesture {
    id: GestureId,
    /// The mode the arc field showed at the start of the gesture.
    displayed_arc_mode: Option<String>,
    tool: String,
    target: Option<(u64, u64, Vec<vectorcraft_doc::NodeId>)>,
    /// The value the field had; `None` for a blank field and for shapes with different values.
    start: Option<f64>,
    opening: Map<String, Value>,
    /// The tool's options as the field last wrote them ([`written_options`]), and `None` once another change has taken
    /// them over.
    latest: Option<(u64, Value)>,
}

fn shape_target(app: &VectorcraftApp) -> Option<(u64, u64, Vec<vectorcraft_doc::NodeId>)> {
    app.session.active().map(|st| (st.uid, st.reverts, st.selection.objects.clone()))
}

/// The values that `options` has for `keys`.
fn options_at(options: &Value, keys: &[&str]) -> Map<String, Value> {
    keys.iter().filter_map(|key| options.get(*key).cloned().map(|value| ((*key).to_owned(), value))).collect()
}

/// Restores the active tool's `options` in field order. The radius writes the array with symmetry on, and the array writes
/// the scalar.
fn restore_tool_options(app: &mut VectorcraftApp, options: &Map<String, Value>, keys: &[&str]) {
    for key in keys {
        if let Some(value) = options.get(*key)
            && let Err(error) = app.run("tool.setOption", json!({"key": key, "value": value}))
        {
            app.status(error);
            break;
        }
    }
}

/// The active tool's options, with how many times `tool.setOption` has set them: a later set to the same values counts
/// as another change too.
fn written_options(app: &VectorcraftApp) -> (u64, Value) {
    (app.session.tool_option_sets(), app.session.tool_options())
}

/// Whether the tool and the selected shape are still as the gesture of `snapshot` left them, and nothing else has set the
/// tool's options since.
fn holds_gesture(app: &VectorcraftApp, snapshot: &ShapeNumberGesture) -> bool {
    snapshot.tool == app.session.tool_id() && snapshot.target == shape_target(app) && snapshot.latest == Some(written_options(app))
}

/// Whether `event` takes the field back to the value that the gesture of `snapshot` began with. An emptied field proposes
/// that value until Enter or Escape.
fn returns_to_start(snapshot: &ShapeNumberGesture, event: &EditEvent<Option<f64>>) -> bool {
    matches!(event, EditEvent::Update { id, value, .. } if *id == snapshot.id && (value.is_none() || *value == snapshot.start))
}

/// Tracks the gesture's starting shape and restores the field's complete tool option group on cancel and when the field
/// is emptied. Tool options are outside the document preview snapshot.
fn shape_number_edits(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    fields: &ShapeFields,
    field: &'static str,
    response: &EditResponse<Option<f64>>,
    mut apply: impl FnMut(&mut VectorcraftApp, f64, Live, Option<&ShapeNumberGesture>),
) {
    if response.events.is_empty() {
        return;
    }
    let keys: &[&str] = match field {
        "arc-start" => &["arcStart", "arcMode"],
        "arc-end" => &["arcEnd", "arcMode"],
        "rect-r" => &["cornerRadius", "cornerRadii"],
        "rect-tl" | "rect-tr" | "rect-br" | "rect-bl" => &["cornerRadii", "cornerRadius"],
        "poly-corners" => &["sides", "points"],
        "poly-spoke" => &["starRatio"],
        "poly-round" => &["rounded"],
        "poly-rand" => &["randomized"],
        "spiral-turns" => &["turns"],
        "spiral-div" => &["divergence"],
        "spiral-inner" => &["innerRadius"],
        _ => std::slice::from_ref(&field),
    };
    let key = response.response.id.with("shape-number-gesture");
    let mut held = ctx.data(|data| data.get_temp::<ShapeNumberGesture>(key));
    for event in response.events.iter() {
        if fields.sets_tool
            && let EditEvent::Begin { id, before, .. } = event
        {
            let (sets, latest) = written_options(app);
            held = Some(ShapeNumberGesture {
                id: *id,
                displayed_arc_mode: fields.values["arcMode"].as_str().map(str::to_owned),
                tool: app.session.tool_id().to_owned(),
                target: shape_target(app),
                start: before.same().copied().flatten(),
                opening: options_at(&latest, keys),
                latest: Some((sets, latest)),
            });
        }
        // Another edit has made the value of a settled gesture an undo step, so the tool keeps it too.
        let settled = event.id().is_some_and(|id| app.settled_previews.contains(&id));
        let returns = held.as_ref().is_some_and(|snapshot| returns_to_start(snapshot, event));
        let restore = match event {
            EditEvent::Cancel { id, before, reason, .. } if held.as_ref().is_some_and(|snapshot| snapshot.id == *id) => {
                let restores = !settled && before.is_some() && !reason.document_moved() && *reason != CancelReason::Removed;
                held.take().filter(|snapshot| restores && holds_gesture(app, snapshot))
            }
            EditEvent::Update { .. } if returns => held.clone().filter(|snapshot| !settled && holds_gesture(app, snapshot)),
            EditEvent::Commit { id, after: None, .. } => {
                held.clone().filter(|snapshot| !settled && snapshot.id == *id && holds_gesture(app, snapshot))
            }
            _ => None,
        };
        // A return to the starting value that restores nothing leaves the options to the change that was made outside the
        // field: what the preview of that value writes to them is put back.
        let previews = matches!(event, EditEvent::Update { value: Some(_), .. });
        let writes = restore.is_some() || (previews && !returns);
        let options = match restore {
            Some(snapshot) => Some(snapshot.opening),
            None => (previews && returns && !settled).then(|| options_at(&app.session.tool_options(), keys)),
        };
        let gesture = held.as_ref().filter(|snapshot| event.id() == Some(snapshot.id));
        if !matches!(event, EditEvent::Cancel { .. }) {
            edits::apply_number_event(app, event, &mut |app, value, phase| apply(app, value, phase, gesture));
        } else if !edits::discard_unowned_cancel(app, event) {
            edits::apply_event(app, event, &EditPath::Preview, &mut |_, _, _| {});
        }
        if let Some(options) = options {
            restore_tool_options(app, &options, keys);
        }
        match event {
            EditEvent::Update { id, .. } => {
                if let Some(snapshot) = held.as_mut().filter(|snapshot| snapshot.id == *id) {
                    snapshot.latest = writes.then(|| written_options(app));
                }
            }
            EditEvent::Commit { id, .. } if held.as_ref().is_some_and(|snapshot| snapshot.id == *id) => held = None,
            EditEvent::Set { .. } => held = None,
            _ => {}
        }
    }
    ctx.data_mut(|data| {
        data.remove::<ShapeNumberGesture>(key);
        if let Some(snapshot) = held {
            data.insert_temp(key, snapshot);
        }
    });
}

impl ShapeFields {
    /// A click's change of the shape: the tool's options, and the selected live shapes in one step.
    fn apply(&self, app: &mut VectorcraftApp, tool_kvs: &[(&str, Value)], live_patch: Value) {
        self.edit(app, tool_kvs, live_patch, Live::Released);
    }

    /// Sets the shape tool's options and edits the selected live shapes in phase `phase` of a field's edit: a
    /// scrub previews them, and its release makes the one step.
    fn edit(&self, app: &mut VectorcraftApp, tool_kvs: &[(&str, Value)], live_patch: Value, phase: Live) {
        if self.sets_tool {
            for (k, v) in tool_kvs {
                app.run("tool.setOption", json!({ "key": *k, "value": v.clone() })).ok();
            }
        }
        if app.session.active().is_some_and(|st| !st.selection.is_empty()) {
            live_run(app, "Live Shape", "addon.shapes.configure", live_patch, phase);
        }
    }

    /// Sets one angle and cuts a whole shape when its angles stop spanning a full turn.
    /// A scrub back to a full turn restores the tool's opening mode along with the document preview.
    fn edit_angle(
        &self,
        app: &mut VectorcraftApp,
        (tool_key, patch_key): (&str, &str),
        value: f64,
        other: Option<f64>,
        phase: Live,
        gesture: Option<&ShapeNumberGesture>,
    ) {
        let patch = json!({ (patch_key): value, "cutWhole": true });
        let angle = (tool_key, json!(value));
        let mode = if self.sets_tool { self.angle_tool_mode(value, other, gesture) } else { None };
        if let Some(mode) = mode {
            self.edit(app, &[angle, ("arcMode", json!(mode))], patch, phase);
        } else {
            self.edit(app, &[angle], patch, phase);
        }
    }

    /// The mode the field shows, with a whole shape cut to a pie when the angle leaves a gap.
    fn angle_tool_mode<'a>(&'a self, value: f64, other: Option<f64>, gesture: Option<&'a ShapeNumberGesture>) -> Option<&'a str> {
        let mode = gesture.and_then(|gesture| gesture.displayed_arc_mode.as_deref()).or(self.values["arcMode"].as_str())?;
        if mode != "whole" {
            return Some(mode);
        }
        let full_turn = other.is_some_and(|other| {
            let span = (value.rem_euclid(360.0) - other.rem_euclid(360.0)).abs();
            span.min(360.0 - span) < 1e-9
        });
        if !full_turn {
            return Some("pie");
        }
        let opening = gesture.and_then(|gesture| gesture.opening.get("arcMode")).and_then(Value::as_str);
        Some(opening.unwrap_or(mode))
    }
}

/// Start and End edit each selected shape using its own arc mode and other angle.
fn draw_arc_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    let (start_deg, end_deg, mode) = (fields.number("arcStart"), fields.number("arcEnd"), fields.values["arcMode"].as_str());
    let start = |ui: &Ui| plain("Start:", start_deg, Some(UnitKind::Degrees), 1, None, ui);
    number(app, ui, fields, "arc-start", "Start:", start, |app, v, phase, gesture| {
        fields.edit_angle(app, ("arcStart", "startAngle"), v, end_deg, phase, gesture);
    });
    let end = |ui: &Ui| plain("End:", end_deg, Some(UnitKind::Degrees), 1, None, ui);
    number(app, ui, fields, "arc-end", "End:", end, |app, v, phase, gesture| {
        fields.edit_angle(app, ("arcEnd", "endAngle"), v, start_deg, phase, gesture);
    });
    const MODES: [Choice; 4] =
        [("pie", "Slice", "target"), ("chord", "Closed", "dc-ellipse-chord"), ("arc", "Arc", "dc-arc"), ("whole", "Open", "dc-ellipse")];
    let Some(m_id) = choice(ui, fields.rank, "Arc", mode.unwrap_or(""), &MODES) else { return };
    let mut tool = vec![("arcMode", json!(m_id))];
    if let Some((start, end)) = start_deg.zip(end_deg).map(|shown| tool_angles(m_id, shown)) {
        tool.extend([("arcStart", json!(start)), ("arcEnd", json!(end))]);
    }
    // Each selected shape keeps its own angles, and the command gives a cut to one that had none.
    fields.apply(app, &tool, json!({ "arcMode": m_id }));
}

/// The angles the shape tool takes with the arc mode `mode` when the fields show `shown`. Open keeps them for the next cut.
fn tool_angles(mode: &str, shown: (f64, f64)) -> (f64, f64) {
    match (spans_full_turn(shown), mode) {
        (false, _) => shown,
        (true, "whole") => (0.0, 0.0),
        (true, _) => DEFAULT_CUT,
    }
}

fn draw_ellipse_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    draw_arc_controls(app, ui, fields);
    if reset(ui, fields.rank) {
        fields.apply(app, &[("arcMode", json!("whole")), ("arcStart", json!(0.0)), ("arcEnd", json!(0.0))], json!({ "reset": true }));
    }
}

/// Link or unlink the corners of a rectangle. With a shape tool that is the tool's option, and linking gives every corner
/// the first one's radius. With the Selection tool it is the Single Corner Radius preference and the shapes stay as they
/// are, as in the Transform panel.
fn link_corners(app: &mut VectorcraftApp, fields: &ShapeFields, linked: bool) {
    if !fields.sets_tool {
        set_pref(app, "singleCornerRadius", linked);
    } else if linked {
        let radius = fields.radii()[0].unwrap_or(0.0);
        fields.apply(app, &[("cornerSymmetry", json!(true))], json!({ "radius": radius }));
    } else {
        app.run("tool.setOption", json!({ "key": "cornerSymmetry", "value": false })).ok();
    }
}

fn draw_rectangle_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    let lengths = general_lengths(app);
    let linked = fields.is_on("cornerSymmetry");
    if let Some(linked) = link(ui, fields.rank, tl!("Link"), Mixed::Same(linked), IconId::new("unlink"), Some(IconId::new("link"))) {
        link_corners(app, fields, linked);
    }
    // A selected shape can be rounder than the radius a tool keeps, which stops at its limit.
    let tool_radius = |r: f64| r.min(MAX_CORNER_RADIUS);
    if linked {
        let radius = |_: &Ui| length("Radius:", fields.linked_radius(), lengths);
        number(app, ui, fields, "rect-r", "Radius:", radius, |app, v, phase, _| {
            let r = v.max(0.0);
            let kept = tool_radius(r);
            fields.edit(app, &[("cornerRadius", json!(kept)), ("cornerRadii", json!([kept, kept, kept, kept]))], json!({ "radius": r }), phase);
        });
    } else {
        let radii = fields.radii();
        for (i, (key, caption)) in [("rect-tl", "TL"), ("rect-tr", "TR"), ("rect-br", "BR"), ("rect-bl", "BL")].into_iter().enumerate() {
            let radius = |_: &Ui| length(caption, radii[i], lengths);
            number(app, ui, fields, key, caption, radius, |app, v, phase, _| {
                let r = v.max(0.0);
                let mut kept = radii.map(|r| tool_radius(r.unwrap_or(0.0)));
                kept[i] = tool_radius(r);
                // Each selected rectangle keeps its own other corners.
                fields.edit(app, &[("cornerRadii", json!(kept))], json!({ "radius": r, "corners": [i] }), phase);
            });
        }
    }
    arc_divider(ui, fields);
    draw_arc_controls(app, ui, fields);
    if reset(ui, fields.rank) {
        fields.apply(
            app,
            &[
                ("cornerRadius", json!(0.0)),
                ("cornerRadii", json!([0.0, 0.0, 0.0, 0.0])),
                ("arcMode", json!("whole")),
                ("arcStart", json!(0.0)),
                ("arcEnd", json!(0.0)),
            ],
            json!({ "reset": true }),
        );
    }
}

/// Whether a selected polygon keeps a ratio from when it was a star.
fn selection_was_star(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        st.selection
            .objects
            .iter()
            .any(|&id| st.doc.node(id).and_then(CustomShape::read).is_some_and(|cs| matches!(cs, CustomShape::Polygon { star_ratio: Some(_), .. })))
    })
}

fn draw_polygon_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    let is_star = fields.is_on("polyIsStar");
    let tools = ToolIcons::of(&app.session.prefs);
    let kinds: [Choice; 2] = [("polygon", "Polygon", icon_for_shape("polygon", tools)), ("star", "Star", icon_for_shape("star", tools))];
    match choice(ui, fields.rank, "Shape", if is_star { "star" } else { "polygon" }, &kinds) {
        // Polygons that were stars take their own ratios back, and the others the default.
        Some("star") if selection_was_star(app) => fields.apply(app, &[("polyIsStar", json!(true))], json!({ "isStar": true })),
        Some("star") => {
            let spoke = fields.number("starRatio").unwrap_or(0.5);
            fields.apply(app, &[("polyIsStar", json!(true))], json!({ "isStar": true, "spokeRatio": spoke }));
        }
        Some(_) => fields.apply(app, &[("polyIsStar", json!(false))], json!({ "isStar": false })),
        None => {}
    }
    let (corners, count) = if is_star { ("Points:", fields.number("points")) } else { ("Sides:", fields.number("sides")) };
    let min = if is_star && !fields.sets_tool { 2 } else { 3 };
    let field = |ui: &Ui| plain(corners, count, None, 0, Some(f64::from(min)..=1000.0), ui);
    number(app, ui, fields, "poly-corners", corners, field, |app, v, phase, _| {
        let c = (v.round() as i32).clamp(min, 1000) as u32;
        fields.edit(app, &[("sides", json!(c)), ("points", json!(c))], json!({ "sides": c }), phase);
    });
    if is_star {
        let field = |ui: &Ui| plain("Ratio", fields.number("starRatio"), None, 2, Some(0.01..=1.0), ui);
        number(app, ui, fields, "poly-spoke", "Ratio", field, |app, v, phase, _| {
            let sr = v.clamp(0.01, 1.0);
            fields.edit(app, &[("starRatio", json!(sr))], json!({ "spokeRatio": sr }), phase);
        });
    }
    let field = |ui: &Ui| plain("Round", fields.number("rounded"), None, 2, Some(-10.0..=10.0), ui);
    number(app, ui, fields, "poly-round", "Round", field, |app, v, phase, _| {
        let rnd = v.clamp(-10.0, 10.0);
        fields.edit(app, &[("rounded", json!(rnd))], json!({ "rounded": rnd }), phase);
    });
    let field = |ui: &Ui| plain("Random", fields.number("randomized"), None, 2, Some(-10.0..=10.0), ui);
    number(app, ui, fields, "poly-rand", "Random", field, |app, v, phase, _| {
        let rand = v.clamp(-10.0, 10.0);
        fields.edit(app, &[("randomized", json!(rand))], json!({ "randomized": rand }), phase);
    });
    arc_divider(ui, fields);
    draw_arc_controls(app, ui, fields);
    if reset(ui, fields.rank) {
        fields.apply(
            app,
            &[("rounded", json!(0.0)), ("randomized", json!(0.0)), ("arcMode", json!("whole")), ("arcStart", json!(0.0)), ("arcEnd", json!(0.0))],
            json!({ "reset": true }),
        );
    }
}

fn draw_spiral_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    let field = |ui: &Ui| plain("Segments", fields.number("turns"), None, 2, Some(0.01..=1024.0), ui);
    number(app, ui, fields, "spiral-turns", "Segments", field, |app, v, phase, _| {
        let tv = v.clamp(0.01, 1024.0);
        fields.edit(app, &[("turns", json!(tv))], json!({ "turns": tv }), phase);
    });
    let field = |ui: &Ui| plain("Ratio", fields.number("divergence"), None, 2, Some(0.0..=1000.0), ui);
    number(app, ui, fields, "spiral-div", "Ratio", field, |app, v, phase, _| {
        let dv = v.clamp(0.0, 1000.0);
        fields.edit(app, &[("divergence", json!(dv))], json!({ "divergence": dv }), phase);
    });
    let field = |ui: &Ui| plain("Inner Radius:", fields.number("innerRadius"), None, 2, Some(0.0..=0.999), ui);
    number(app, ui, fields, "spiral-inner", "Inner Radius:", field, |app, v, phase, _| {
        let iv = v.clamp(0.0, 0.999);
        fields.edit(app, &[("innerRadius", json!(iv))], json!({ "innerRadius": iv }), phase);
    });
    if reset(ui, fields.rank) {
        fields.apply(app, &[("turns", json!(3.0)), ("divergence", json!(1.0)), ("innerRadius", json!(0.0))], json!({ "reset": true }));
    }
}

fn draw_box3d_controls(app: &mut VectorcraftApp, ui: &mut Ui, fields: &ShapeFields) {
    for (lbl, a_key, p_key) in [("X:", "angleX", "parallelX"), ("Y:", "angleY", "parallelY"), ("Angle:", "angleZ", "parallelZ")] {
        let field = |ui: &Ui| plain(lbl, fields.number(a_key), Some(UnitKind::Degrees), 1, None, ui);
        number(app, ui, fields, a_key, lbl, field, |app, v, phase, _| {
            fields.edit(app, &[(a_key, json!(v))], json!({ a_key: v }), phase);
        });
        let parallel = fields.values[p_key].as_bool().map_or(Mixed::Mixed, Mixed::Same);
        // Each axis has a button of its own, so its name starts with the axis.
        let name = format!("{} {}", caption_of(lbl), tl!("Link"));
        if let Some(next) = link(ui, fields.rank, &name, parallel, IconId::new("dc-line"), None) {
            fields.apply(app, &[(p_key, json!(next))], json!({ p_key: next }));
        }
    }
    if reset(ui, fields.rank) {
        fields.apply(
            app,
            &[
                ("angleX", json!(30.0)),
                ("angleY", json!(30.0)),
                ("angleZ", json!(0.0)),
                ("parallelX", json!(false)),
                ("parallelY", json!(true)),
                ("parallelZ", json!(false)),
            ],
            json!({ "reset": true }),
        );
    }
}

/// The toolbar icon of the shape tool `id` in the set `tools` (Tool Icons), so the Control bar's shape buttons show the
/// same icon.
fn icon_for_shape(id: &str, tools: ToolIcons) -> &'static str {
    vectorcraft_tools::tool_info(id).map_or("square-dashed", |t| tools.tool_icon(t.icon))
}

#[cfg(test)]
mod tests {
    use craft::behavior::IconId;
    use craft::ui::contract::Role;
    use craft::ui::primitives::has_icon;
    use egui::{Key, Modifiers, vec2};
    use serde_json::json;

    use super::{ToolIcons, icon_for_shape};
    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;

    /// Another edit keeps a count typed for the Star tool's selected star as an undo step. Clearing the field after that
    /// and leaving it with Enter or Escape changes neither the star nor the tool's options.
    #[test]
    fn a_blank_shape_field_keeps_what_another_edit_settled() {
        for end in [Key::Enter, Key::Escape] {
            clear_a_settled_count(end);
        }
    }

    /// Types a count, settles it, clears the field and presses `end`.
    fn clear_a_settled_count(end: Key) {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        app.run("tool.select", json!({"tool": "star"})).unwrap();
        let star = json!({"cx": 100, "cy": 100, "radius1": 50, "radius2": 25, "points": 5});
        let id = app.run("shape.star", star).unwrap()["id"].clone();
        app.run("select.set", json!({ "ids": [id] })).unwrap();
        let state = |panel: &Panel| {
            let app = panel.app();
            let st = app.session.active().unwrap();
            (app.session.tool_options_of("star"), st.doc.node(st.selection.objects[0]).unwrap().clone(), st.history.undo.len())
        };

        let mut panel = Panel::new(app, crate::toolbar::control_bar_options);
        panel.room(vec2(2200.0, 200.0));
        panel.frame();
        let before = state(&panel);
        panel.click_role("Points", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("7");
        crate::edits::settle_other_preview(&mut panel.app(), None);
        let settled = state(&panel);
        assert_eq!(settled.2, before.2 + 1, "{end:?}: the typed count is a step");
        assert!(settled.0 != before.0, "{end:?}: the tool has the typed count");
        panel.key(Key::A, Modifiers::COMMAND);
        panel.key(Key::Backspace, Modifiers::NONE);
        panel.key(end, Modifiers::NONE);
        panel.frame();
        assert!(state(&panel) == settled, "{end:?}: the cleared field changes nothing more");
    }

    /// The Control bar's shape buttons look their icons up by tool id; an id that names no tool
    /// would show the placeholder instead of the toolbar's icon. In each Tool Icons set they show
    /// the toolbar's icon of that set.
    #[test]
    fn every_shape_button_shows_its_tools_icon() {
        crate::icons::register();
        for set in [ToolIcons::Current, ToolIcons::Classic] {
            for id in ["box3d", "rectangle", "ellipse", "polygon", "star", "spiral"] {
                let tool = vectorcraft_tools::tool_info(id).unwrap_or_else(|| panic!("{id} is a tool"));
                let icon = icon_for_shape(id, set);
                assert_eq!(icon, set.tool_icon(tool.icon), "{id} in {set:?}");
                assert!(has_icon(&IconId::new(icon)), "{id}'s icon {icon} in {set:?} isn't an icon");
            }
            assert_eq!(icon_for_shape("no-such-tool", set), "square-dashed");
        }
    }
}
