//! Transform panel: reference point, X/Y/W/H with the constrain link, rotate and shear, flips,
//! live-shape properties and the Scale Corners / Scale Strokes & Effects / Align to Pixel Grid
//! options. While the Artboard tool is in use it shows and edits the active artboard's X/Y/W/H
//! instead (a new W or H resizes every selected artboard), and with only ruler guides selected
//! their X (vertical guides) and Y (horizontal ones), and a Rotate field that turns them.

use std::ops::RangeInclusive;
pub(crate) use vectorcraft_ui_dialogs::panels::transform::SQUARE_BOX;

use craft::behavior::CancelReason;
use craft::behavior::EditEvent;
use craft::behavior::IconId;
use craft::behavior::Mixed;
use craft::behavior::geometry::BoxState;
use craft::draw::ui::transform::{
    FieldArrangement, SizeUnit, TransformField, TransformFields, TransformFieldsOutput, TransformGroups, TransformRow, TransformSource,
};
use craft::keymap::CommandRef;
use craft::ui::buttons::IconButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, GlyphLabel, LabelKind, LabelPress, LeastWidth, Props, Show, ShowContainer, SideLabel, Sizing};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::{Anchor9, ReferencePointLook};
use craft::ui::popover::Popover;
use craft::ui::runtime::access::{Politeness, announce};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{UnitKind, WheelScope, with_env};
use craft::ui::runtime::focus;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::text::{NumberField, NumberOutput, NumberPick, StepArrows};
use craft_geom::{Point, Rect, Vec2};
use egui::{IdSalt, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::hit::drawn_object;
use vectorcraft_doc::{LiveShape, Node, NodeKind, OrientedBox, Selection, Unit};
use vectorcraft_engine::Prefs;
use vectorcraft_tools::drawn::selection_on_canvas;

use super::first_selected;
use crate::VectorcraftApp;
use crate::caches::PixelAligned;
use crate::canvas::rulers::{self, general_lengths};
use crate::edits::{EditPath, apply_edits, apply_event, apply_number, apply_number_event, discard_unowned_cancel, end_preview};
use crate::fields::stops_stepper;
use crate::panel_docking::visible;
use crate::panels::{Live, part_hidden, popup_view, set_part_hidden};

mod shape;
pub(crate) use shape::{live_shape_rows, shape_edit_target};

pub const ANGLE_PRESETS: [f64; 9] = [-180.0, -135.0, -90.0, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0];
/// The shear angle's presets: steep enough to be useful, short of the degenerate ±90°.
pub const SHEAR_PRESETS: [f64; 9] = [-60.0, -45.0, -30.0, -15.0, 0.0, 15.0, 30.0, 45.0, 60.0];

/// The panel's part key whose Hide Options flag hides the option checkboxes.
const HIDE_OPTIONS_KEY: &str = "xf-hide-options";

const HIDE_OPTIONS: &str = "ui.transform.hideOptions";
const SHOW_ON_SHAPE_CREATION: &str = "ui.transform.showOnShapeCreation";
const FLIP_HORIZONTAL: &str = "ui.transform.flipHorizontal";
pub const SCALE_PERCENTAGE: &str = "ui.transform.scalePercentage";
const FLIP_VERTICAL: &str = "ui.transform.flipVertical";
const SCALE_CORNERS: &str = "ui.transform.scaleCorners";
const SCALE_STROKES: &str = "ui.transform.scaleStrokes";
const TYPE_GLYPH_BOUNDS: &str = "ui.transform.typeGlyphBounds";
const ALIGN_NEW_OBJECTS: &str = "ui.transform.alignNewObjects";
const REGISTRATION_POINT: &str = "ui.transform.registrationPoint";

/// A check box that turns a preference on and off, with the panel command that does the same.
pub(crate) struct OptionCheck {
    /// The command that flips it ([`run`]).
    pub(crate) command: &'static str,
    label: &'static str,
    /// The preference it writes.
    pub(crate) key: &'static str,
    on: fn(&Prefs) -> bool,
}

impl OptionCheck {
    /// The label in the interface language.
    pub(crate) fn text(&self) -> &'static str {
        tl!(self.label)
    }

    /// Whether the preference is on.
    pub(crate) fn is_on(&self, app: &VectorcraftApp) -> bool {
        (self.on)(&app.session.prefs)
    }
}

/// The check boxes of the panel and of the More Options popover in the Properties panel. The command search lists them.
pub(crate) static OPTION_CHECKS: [OptionCheck; 2] = [
    OptionCheck { command: SCALE_CORNERS, label: tl_later!("Scale Corners"), key: "scaleCorners", on: |prefs| prefs.scale_corners },
    OptionCheck { command: SCALE_STROKES, label: tl_later!("Scale Strokes & Effects"), key: "scaleStrokes", on: |prefs| prefs.scale_strokes },
];

/// The object Rotate field's running edit: the document uid and revision its edit target was taken at (`key`), the uid
/// and revision its latest preview left (`revision`), the field's widget id, and the stable identity of the interaction that
/// preview runs in.
#[derive(Clone, Copy, Debug)]
struct RotateFieldTarget {
    key: (u64, u64),
    revision: (u64, u64),
    field: egui::Id,
    interaction_id: Option<u64>,
}

/// What the Transform panel's reference point and popover remember while the app runs.
#[derive(Clone, Debug)]
pub struct TransformUi {
    /// The shared reference point (0 to 8): the Transform panel, the Control bar, the Artboards bar and Artboard Options
    /// read and set it.
    pub reference_point: usize,
    /// Whether the Transform popover under the Control bar's link is open.
    pub popover: bool,
    /// The popover closed at the press of the click still running: a click on an X:, Y:, W: or H: caption that
    /// closed it at its press leaves it closed.
    closed_by_press: bool,
    /// The point a field's running gesture turns or shears about ([`gesture_origin`]).
    gesture_origin: Value,
    /// The reference a W or H gesture sizes from, keyed by the interaction and its baseline revision.
    gesture_reference: Option<((u64, u64), PanelReference)>,
    /// The artboards' rectangles when a field's running gesture began ([`live_artboard`]).
    gesture_boards: Vec<Rect>,
    /// The interaction ID and ruler origin at the start of an artboard X or Y gesture.
    gesture_zero: Option<(u64, Point)>,
    /// The document uid and revision after the Rotate field's last preview.
    rotate_preview_left: Option<(u64, u64)>,
    /// The object Rotate field's running edit ([`RotateFieldTarget`]).
    rotate_edit_target: Option<RotateFieldTarget>,
    /// The document uid and revision [`selection_target`] last worked out its target at, with that target.
    selection_edit_target: Option<((u64, u64), IdSalt)>,
    /// Caches the selection's size scope by document ID and revision.
    selection_size_scope: Option<((u64, u64), IdSalt)>,
    /// Stores the selection's size scope, General unit at the time of the pick, and picked unit.
    pub(crate) size_unit: Option<(IdSalt, Unit, Unit)>,
    /// Stores the artboards' size scope, General unit at the time of the pick, and picked unit.
    pub(crate) artboard_size_unit: Option<(IdSalt, Unit, Unit)>,
}

/// The Control popover and the two inspectors must keep processing an open or interrupted edit.
pub(crate) fn memo_pending(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let panel = &app.ui.transform_panel;
    panel.popover
        || panel.rotate_preview_left.is_some()
        || (panel.closed_by_press && ctx.input(|input| input.pointer.any_down() || input.pointer.any_released()))
}

impl Default for TransformUi {
    fn default() -> Self {
        TransformUi {
            reference_point: 4,
            popover: false,
            closed_by_press: false,
            gesture_origin: Value::Null,
            gesture_reference: None,
            gesture_boards: Vec::new(),
            gesture_zero: None,
            rotate_preview_left: None,
            rotate_edit_target: None,
            selection_edit_target: None,
            selection_size_scope: None,
            size_unit: None,
            artboard_size_unit: None,
        }
    }
}

/// The nine points of a box in the order of the reference point index (row by row from the top left).
const ANCHORS: [Anchor9; 9] = [
    Anchor9::TopLeft,
    Anchor9::Top,
    Anchor9::TopRight,
    Anchor9::Left,
    Anchor9::Centre,
    Anchor9::Right,
    Anchor9::BottomLeft,
    Anchor9::Bottom,
    Anchor9::BottomRight,
];

/// The reference point index of `anchor`.
fn anchor_index(anchor: Anchor9) -> usize {
    ANCHORS.iter().position(|a| *a == anchor).unwrap_or(4)
}

/// Proportional size: the other dimension when one changes with the link on.
pub fn constrained(w: f64, h: f64, new_w: Option<f64>, new_h: Option<f64>) -> (f64, f64) {
    match (new_w, new_h) {
        (Some(nw), _) if w.abs() > 1e-9 => (nw, h * nw / w),
        (_, Some(nh)) if h.abs() > 1e-9 => (w * nh / h, nh),
        (a, b) => (a.unwrap_or(w), b.unwrap_or(h)),
    }
}

/// The artboard the Artboard tool has active, while that tool is in use.
fn tool_artboard(app: &VectorcraftApp) -> Option<(usize, Rect)> {
    if app.session.tool_id() != "artboard" {
        return None;
    }
    let i = usize::try_from(app.session.tool_options().get("active")?.as_u64()?).ok()?;
    app.session.active()?.doc.artboards.get(i).map(|a| (i, a.rect))
}

/// Where an artboard goes when the panel sets its X, Y, W or H: the reference point `refi` moves to
/// the new X/Y or stays put while the size changes (both sides together when `link` is on). A side
/// that changes becomes at least 1 pt, the shortest an artboard takes.
pub fn artboard_rect(r: Rect, refi: usize, x: Option<f64>, y: Option<f64>, w: Option<f64>, h: Option<f64>, link: bool) -> Rect {
    let (w0, h0) = (r.width(), r.height());
    let (nw, nh) = if link { constrained(w0, h0, w, h) } else { (w.unwrap_or(w0), h.unwrap_or(h0)) };
    let side = |new: f64, old: f64| if new == old { new } else { new.max(1.0) };
    sized_rect(r, refi, (x, y), (side(nw, w0), side(nh, h0)))
}

/// `r` made `nw` by `nh`: its reference point `refi` stays put, or moves to the `x` or `y` given.
pub(crate) fn sized_rect(r: Rect, refi: usize, (x, y): (Option<f64>, Option<f64>), (nw, nh): (f64, f64)) -> Rect {
    let rp = craft_geom::reference_point(r, refi);
    let (w0, h0) = (r.width(), r.height());
    // Where the reference point sits across the box (0, ½ or 1 of each side).
    let fx = if w0 > 1e-9 { (rp.x - r.x0) / w0 } else { 0.0 };
    let fy = if h0 > 1e-9 { (rp.y - r.y0) / h0 } else { 0.0 };
    let (x0, y0) = (x.unwrap_or(rp.x) - fx * nw, y.unwrap_or(rp.y) - fy * nh);
    Rect::new(x0, y0, x0 + nw, y0 + nh)
}

/// Where the Transform panel and the Properties panel's Transform section measure the selection
/// from, or turn, shear and flip it about ([`panel_reference`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelReference {
    /// The reference point (0 to 8) of the selection's box that `object.setBounds` keeps in place
    /// or moves to a new X or Y, and that the locator shows.
    pub index: usize,
    /// The point on the page: that reference point, or a symbol instance's registration point.
    pub point: Point,
    /// `point` less the box's reference point `index` (zero unless the registration point lies on
    /// none of the box's nine points, as on a sheared instance, or on one turned by an angle that is
    /// not a multiple of 90° in the box square to the page).
    shift: Vec2,
    /// Whether the page reference is a projected symbol registration point.
    projected: bool,
}

impl PanelReference {
    /// The `x` and `y` of `object.setBounds` that put [`Self::point`] at `x`, `y` on the page.
    pub fn bounds_xy(&self, x: f64, y: f64) -> (f64, f64) {
        (x - self.shift.x, y - self.shift.y)
    }

    /// The `origin` of `object.setBounds` that keeps [`Self::point`] in place while the selection is sized; `None`
    /// when the point is the box's own unprojected reference point, which `object.setBounds` keeps.
    fn kept_origin(&self) -> Option<serde_json::Value> {
        (self.shift != Vec2::ZERO || self.projected).then(|| self.origin())
    }

    /// The `origin` param of the rotations, shears and reflections: [`Self::point`].
    pub fn origin(&self) -> serde_json::Value {
        json!([self.point.x, self.point.y])
    }
}

/// The reference of box `bx` of the selection for the Transform panel and the Properties panel's
/// Transform section: the shared reference point (`app.ui.transform_panel`); with Use Registration
/// Point for Symbol on and one symbol instance selected, its symbol's registration point (Symbol
/// Options › Registration) where the instance's transform puts it, with the box's reference point
/// nearest it: after a flip the art's top-left corner is the box's top-right one. X, Y, W and H go by
/// the box square to the page ([`VectorcraftApp::selection_page_box`]), and so do Scale by Percentage and
/// the flips; the rotations and the shears go by the bounding box, which turns with the art, so a
/// selection turned and turned back is where it was. With Keep Bounding Box Square to the Page on, that box is
/// square to the page as well.
pub fn panel_reference(app: &VectorcraftApp, bx: &OrientedBox) -> PanelReference {
    let Some((q, projected)) = symbol_registration(app) else {
        let index = app.ui.transform_panel.reference_point;
        return PanelReference { index, point: bx.reference_point(index), shift: Vec2::ZERO, projected: false };
    };
    // The nearest of the box's nine points, measured in the box's own frame.
    let (local, r) = (bx.to_local(q), bx.rect);
    let third = |v: f64, start: f64, len: f64| if len > 1e-9 { ((v - start) / len * 2.0).round().clamp(0.0, 2.0) as usize } else { 1 };
    let index = third(local.y, r.y0, r.height()) * 3 + third(local.x, r.x0, r.width());
    PanelReference { index, point: q, shift: q - bx.reference_point(index), projected }
}

/// The page point the reference of the selection's bounding box is at, as the `origin` param of rotations
/// and shears; `Null` with nothing selected.
pub(crate) fn reference_origin(app: &mut VectorcraftApp) -> Value {
    app.selection_box().map_or(Value::Null, |b| panel_reference(app, &b).origin())
}

/// [`reference_origin`] on the bounding box at the angle the objects keep, also with Keep Bounding Box Square to
/// the Page on: the `origin` param of a flip along that box.
fn kept_reference_origin(app: &mut VectorcraftApp) -> Value {
    let kept = app.session.active().filter(|st| st.selection.anchors.is_empty()).and_then(|st| app.session.kept_box(&st.selection.objects));
    match kept {
        Some(b) => panel_reference(app, &b).origin(),
        None => reference_origin(app),
    }
}

/// [`reference_origin`] on the box square to the page, which X, Y, W and H go by: the `origin` param of
/// a transform along the page's axes.
pub(crate) fn page_reference_origin(app: &mut VectorcraftApp) -> Value {
    app.selection_page_box().map_or(Value::Null, |b| panel_reference(app, &b).origin())
}

/// [`reference_origin`] for a value of a field's gesture: where it was when the gesture began, since the gesture's
/// previews move the box it is measured on.
fn gesture_origin(app: &mut VectorcraftApp) -> Value {
    if !app.session.in_interaction() {
        app.ui.transform_panel.gesture_origin = reference_origin(app);
    }
    app.ui.transform_panel.gesture_origin.clone()
}

/// Where the registration point of the one selected symbol instance is on the page, while Use
/// Registration Point for Symbol is on ([`vectorcraft_doc::Document::instance_registration_point`]).
fn symbol_registration(app: &VectorcraftApp) -> Option<(Point, bool)> {
    if !app.session.prefs.use_registration_point_for_symbol {
        return None;
    }
    let st = app.session.active()?;
    let [id] = st.selection.objects.as_slice() else { return None };
    let shown = drawn_object(&st.doc, *id)?;
    if !matches!(shown.kind, NodeKind::SymbolInstance { .. }) {
        return None;
    }
    let (flat, projected) = st.doc.instance_registration_points(&shown, st.doc.node_boxes().of(&shown))?;
    Some((projected.unwrap_or(flat), projected.is_some() && st.selection.anchors.is_empty()))
}

/// The Transform panel menu's choices for what the panel transforms: the value of the
/// `transformPanelPatterns` preference each sets, and the id of its menu row.
const PATTERN_MODES: [(&str, &str); 3] =
    [("object", "ui.transform.objectOnly"), ("pattern", "ui.transform.patternOnly"), ("both", "ui.transform.both")];

/// Run transform command `cmd` from the Transform panel or the Properties panel's Transform
/// section with `params` and the `objects` and `patterns` switches of the panel menu's Transform
/// Object Only (the object; its pattern fills and strokes stay as they are), Transform Pattern
/// Only (the pattern tiles alone) or Transform Both. Until one is chosen (`default`, or any other
/// value) neither is passed: patterns follow General › Transform Pattern Tiles. → the command's result.
fn try_transform(app: &mut VectorcraftApp, cmd: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
    let params = panel_params(app, params);
    app.run(cmd, params)
}

/// `params` of a transform of the selection by the box the canvas and the panels show, with `drawn` set when a blend
/// draws a selected object away from where it is stored. A preview runs on the document and the selection its
/// interaction began with, so those decide.
pub(crate) fn on_canvas(app: &VectorcraftApp, params: serde_json::Value) -> serde_json::Value {
    let Some(st) = app.session.active() else { return params };
    let (doc, selection) = st.interaction.as_ref().map_or((&st.doc, &st.selection), |it| (&it.doc, &it.selection));
    selection_on_canvas(doc, selection, params)
}

/// `params` for a transform command run from the Transform panel: [`with_pattern_switches`] and [`on_canvas`].
pub(crate) fn panel_params(app: &VectorcraftApp, params: serde_json::Value) -> serde_json::Value {
    on_canvas(app, with_pattern_switches(app, params))
}

/// [`try_transform`] for a value of a field's gesture in its phase `live`: each value previews the transform from where
/// the gesture began, and the release keeps the last as one undo step. A typed value previews as it is typed and applies
/// again with its Enter's modifiers (Alt: to a copy), and a relative transform (a shear, a pattern-only move) applies
/// once. An error shows in the status bar.
fn live_transform(app: &mut VectorcraftApp, cmd: &str, params: serde_json::Value, live: Live) {
    let params = panel_params(app, params);
    let label = vectorcraft_engine::find_command(cmd).map_or(cmd, |spec| spec.label);
    super::live_run(app, label, cmd, params, live);
}

/// `params` with the `objects` and `patterns` switches [`try_transform`] adds.
pub fn with_pattern_switches(app: &VectorcraftApp, mut params: serde_json::Value) -> serde_json::Value {
    let switches = match app.session.prefs.transform_panel_patterns.as_str() {
        "object" => Some((true, false)),
        "pattern" => Some((false, true)),
        "both" => Some((true, true)),
        _ => None,
    };
    if let Some((objects, patterns)) = switches {
        params["objects"] = json!(objects);
        params["patterns"] = json!(patterns);
    }
    params
}

/// The panel menu's checked choice of [`PATTERN_MODES`]: the one chosen, else (`default`) what
/// General › Transform Pattern Tiles makes the panel do, Transform Both when it is on and
/// Transform Object Only when it is off.
fn pattern_mode(app: &VectorcraftApp) -> &'static str {
    let prefs = &app.session.prefs;
    PATTERN_MODES.iter().map(|(v, _)| *v).find(|v| *v == prefs.transform_panel_patterns).unwrap_or(if prefs.transform_pattern_tiles {
        "both"
    } else {
        "object"
    })
}

/// Set artboard `index` to a new X, Y, W or H from reference point `refi` ([`artboard_rect`]) with
/// `artboard.setProps`, passing the Artboard tool's Move and Scale Artwork with Artboard options as
/// `moveArt` and `scaleArt`; an error is shown in the status bar. A new X or Y moves artboard
/// `index` alone; a new W or H resizes every selected artboard about its own reference point
/// ([`crate::panels::artboards::resized_with`]), in one undo step.
pub fn set_artboard(app: &mut VectorcraftApp, index: usize, refi: usize, xywh: [Option<f64>; 4], link: bool) {
    let rects: Vec<Rect> = app.session.active().map(|d| d.doc.artboards.iter().map(|a| a.rect).collect()).unwrap_or_default();
    let Some(p) = artboard_props(app, index, refi, xywh, link, &rects) else { return };
    if let Err(e) = app.run("artboard.setProps", p) {
        app.status(e);
    }
}

/// [`set_artboard`] for a value of a field's gesture in its phase `live`: each value previews from the artboards as the
/// gesture began, and the release keeps the last as one undo step, so Cmd+Enter keeps the proportions the artboard had
/// before the typed value previewed.
fn live_artboard(app: &mut VectorcraftApp, index: usize, refi: usize, xywh: [Option<f64>; 4], link: bool, live: Live) {
    if !app.session.in_interaction() {
        app.ui.transform_panel.gesture_boards = app.session.active().map(|d| d.doc.artboards.iter().map(|a| a.rect).collect()).unwrap_or_default();
    }
    let rects = &app.ui.transform_panel.gesture_boards;
    if let Some(p) = artboard_props(app, index, refi, xywh, link, rects) {
        const CMD: &str = "artboard.setProps";
        let label = vectorcraft_engine::find_command(CMD).map_or(CMD, |spec| spec.label);
        super::live_run(app, label, CMD, p, live);
    }
}

/// The zero that an artboard's X and Y count from: the ruler origin, or during a gesture of X or Y the ruler origin at
/// its start. Artboard rulers count from the artboard's corner, which each preview of the gesture moves.
fn artboard_zero(app: &VectorcraftApp) -> Point {
    let interaction = size_preview_key(app).map(|(id, _)| id);
    let kept = app.ui.transform_panel.gesture_zero.filter(|(id, _)| Some(*id) == interaction);
    kept.map_or_else(|| app.ruler_origin(), |(_, zero)| zero)
}

/// The `artboard.setProps` params of [`set_artboard`] for the artboards at `rects`; `None` when none changes.
fn artboard_props(app: &VectorcraftApp, index: usize, refi: usize, xywh: [Option<f64>; 4], link: bool, rects: &[Rect]) -> Option<Value> {
    let [x, y, w, h] = xywh;
    let indices = if x.is_none() && y.is_none() { crate::panels::artboards::resized_with(app, index) } else { vec![index] };
    let common = json!({"scaleArt": crate::panels::artboards::scale_art(app), "moveArt": crate::panels::artboards::move_art(app)});
    let entries = indices
        .iter()
        .filter_map(|&i| {
            let n = artboard_rect(*rects.get(i)?, refi, x, y, w, h, link);
            Some(json!({"index": i, "x": n.x0, "y": n.y0, "width": n.width(), "height": n.height()}))
        })
        .collect();
    crate::panels::artboards::set_props_params(common, entries)
}

/// How an edit of the fields was made: the link or Cmd+Enter keeps the proportions, Alt+Enter copies.
#[derive(Clone, Copy)]
struct Intent {
    proportional: bool,
    copy: bool,
}

/// The groups of the panel's form: the reference point, X and Y, W and H with the link.
pub(crate) fn panel_groups() -> TransformGroups {
    let mut groups = TransformGroups::NONE;
    groups.reference = true;
    groups.position = true;
    groups.size = true;
    groups
}

/// The length, in points, that [`field_box`] gives a side with none. The fields show it as 0.
const THINNEST: f64 = 1e-5;

/// The box the transform fields edit for `bx`, its corners clockwise from the top left with the reference as the pivot,
/// and the box they measure its scale from. The fields cannot scale a box that has a side with no length, such as the
/// height of a horizontal line, along either side. Here that side is [`THINNEST`], laid out so that the reference point
/// stays where it is.
fn field_box(app: &VectorcraftApp, bx: &OrientedBox) -> (BoxState, Rect) {
    let r = bx.rect;
    let flat = |length: f64| length.abs() < THINNEST;
    let reference = panel_reference(app, bx);
    let (column, row) = (reference.index % 3, reference.index / 3);
    let side = |from: f64, to: f64, place: usize| {
        if !flat(to - from) {
            return (from, to);
        }
        let start = from - THINNEST * place as f64 / 2.0;
        (start, start + THINNEST)
    };
    let ((x0, x1), (y0, y1)) = (side(r.x0, r.x1, column), side(r.y0, r.y1, row));
    let thin = OrientedBox { rect: Rect::new(x0, y0, x1, y1), ..*bx };
    let corners = [0, 2, 8, 6].map(|index| thin.reference_point(index));
    // A scale measured from a side this short would leave a typed length no room below its limit.
    let start = |length: f64| if flat(length) { 100.0 } else { length };
    (BoxState::new(corners, reference.point), Rect::from_origin_size(r.origin(), (start(r.width()), start(r.height()))))
}

/// The transform fields over `state` (none: every field blank and disabled).
fn fields<'a>(app: &VectorcraftApp, state: Option<BoxState>, start: Rect, groups: TransformGroups, bar: bool) -> TransformFields<'a> {
    let has = state.is_some();
    let row = state.map_or_else(Bind::kept, |s| Bind::given(TransformRow::new(s, 0.0)));
    let fields = TransformFields::new(tl!("Transform"), row, start, Bind::given(app.session.prefs.constrain_proportions)).groups(groups).enabled(has);
    if bar { fields.bar() } else { fields.arrangement(FieldArrangement::PositionFirstColumnOrder) }
}

/// Runs `body` with its number fields taking the mouse wheel while the pointer is over them, focused or not. A trackpad
/// steps only a focused field and otherwise scrolls the panel.
fn with_hover_wheel<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    with_env(ui, |set| set.wheel = Some(WheelScope::Free), body)
}

/// Shows X and Y in the General unit. W and H use the picked unit for `scope` or the General unit.
/// The W and H menu lists units when the preference is on. Changing `target` discards uncommitted input.
pub(crate) fn show_fields(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    fields: TransformFields<'_>,
    target: IdSalt,
    scope: SizeScope,
) -> TransformFieldsOutput {
    let general = app.session.general_unit();
    let mut rulers = rulers::general_rulers(app);
    if matches!(scope, SizeScope::Artboards(_)) {
        rulers.zero = artboard_zero(app);
    }
    let size = match picked_size_unit(app, general, scope) {
        Some(unit) => {
            let axis = rulers::length_axis(unit);
            SizeUnit::length(axis, axis)
        }
        None => SizeUnit::length(rulers.x, rulers.y),
    };
    let choices = app.session.prefs.size_unit_menu.then(rulers::size_units);
    let mut fields = fields
        .rulers(rulers)
        .size_unit(size)
        .length_decimals(rulers::length_decimals)
        .reference_look(ReferencePointLook::Squares)
        .edit_target(target);
    if let Some(choices) = &choices {
        fields = fields.size_units(choices);
    }
    let out = with_length_steps(app, fields).show(ui);
    if let Some(unit) = out.unit_picked.and_then(rulers::unit_of) {
        let choice = (unit != general).then(|| (scope.key(app), general, unit));
        *scope.slot(&mut app.ui.transform_panel) = choice;
        // The pick was made on one field and changes both.
        let said = crate::i18n::fmt(tl!("Width and Height in {unit}"), &[("unit", tl!(unit.label()))]);
        announce(ui.ctx(), said, Politeness::Polite);
        // The same fields can show in a panel or bar drawn before this one.
        ui.ctx().request_repaint();
    }
    out
}

/// Identifies which fields share a picked size unit.
#[derive(Clone, Copy)]
pub(crate) enum SizeScope {
    /// The document's selection, shared by the Transform and Properties panels, the Control bar, and Crop Image.
    Selection,
    /// The document and its selected artboards.
    Artboards(IdSalt),
}

impl SizeScope {
    fn slot(self, panel: &mut TransformUi) -> &mut Option<(IdSalt, Unit, Unit)> {
        match self {
            Self::Selection => &mut panel.size_unit,
            Self::Artboards(_) => &mut panel.artboard_size_unit,
        }
    }

    fn key(self, app: &mut VectorcraftApp) -> IdSalt {
        match self {
            Self::Selection => selection_scope(app),
            Self::Artboards(key) => key,
        }
    }
}

/// Returns the picked size unit while the menu is enabled and the scope and General unit match.
/// Clears the choice when any of these conditions fails.
fn picked_size_unit(app: &mut VectorcraftApp, general: Unit, scope: SizeScope) -> Option<Unit> {
    let (picked_for, base, unit) = (*scope.slot(&mut app.ui.transform_panel))?;
    if app.session.prefs.size_unit_menu && base == general && picked_for == scope.key(app) {
        return Some(unit);
    }
    *scope.slot(&mut app.ui.transform_panel) = None;
    None
}

/// Clears stale size unit choices even when the fields are hidden.
pub(crate) fn sync_size_units(app: &mut VectorcraftApp) {
    if app.ui.transform_panel.size_unit.is_none() && app.ui.transform_panel.artboard_size_unit.is_none() {
        return;
    }
    let general = app.session.general_unit();
    let _ = picked_size_unit(app, general, SizeScope::Selection);
    if app.ui.transform_panel.artboard_size_unit.is_some() {
        let count = app.session.active().map_or(0, |st| st.doc.artboards.len());
        let index = tool_artboard(app).map_or_else(|| super::artboards::selected(app, count), |(index, _)| index);
        let scope = artboard_size_scope(app, index);
        let _ = picked_size_unit(app, general, scope);
    }
}

/// The scope of artboard `index`'s size unit: the active document since its last Revert and the artboards selected with
/// it, locked ones included.
fn artboard_size_scope(app: &VectorcraftApp, index: usize) -> SizeScope {
    let selected = app.session.active().and_then(|st| {
        st.doc.artboards.get(index)?;
        Some((st.uid, st.reverts, artboard_ids(app, super::artboards::renamed_with(app, index))))
    });
    SizeScope::Artboards(IdSalt::new(selected))
}

/// Identifies the active document since its last Revert and its selection, across Undo and Redo.
fn selection_scope(app: &mut VectorcraftApp) -> IdSalt {
    let Some(st) = app.session.active() else { return IdSalt::new(None::<()>) };
    let key = (st.uid, st.revision);
    if let Some((cached, scope)) = app.ui.transform_panel.selection_size_scope
        && cached == key
    {
        return scope;
    }
    let scope = selection_salt((st.uid, st.reverts), &st.selection);
    app.ui.transform_panel.selection_size_scope = Some((key, scope));
    scope
}

/// `fields` with X, Y, W and H stepping by their unit's own step (0.1 cm, 0.1 in, 1 mm) while Smaller Steps for X, Y, W
/// and H in Large Units is on, else by one whole unit.
fn with_length_steps<'a>(app: &VectorcraftApp, fields: TransformFields<'a>) -> TransformFields<'a> {
    if app.session.prefs.transform_unit_steps { fields.length_steps(UnitKind::step) } else { fields }
}

/// The active document's identity across content replacements: its id and its revert, history restore and rollback
/// counters, after any of which the same node id can name another object.
fn document_target(app: &VectorcraftApp) -> Option<(u64, u64, u64, u64)> {
    app.session.active().map(|st| (st.uid, st.reverts, st.history_restores, st.rollbacks))
}

/// The target of the fields that show and set a value of the selection, such as X, Y, W and H, Path Length, the Anchor
/// Inspector's fields and Fold Angle. It includes the document, selected objects, anchors, segments, ruler guides, the
/// selected symbol part or Objects on Path member, and selected type paths.
/// The cache uses the active document's ID and revision.
pub(crate) fn selection_target(app: &mut VectorcraftApp) -> IdSalt {
    let Some(st) = app.session.active() else { return IdSalt::new(None::<()>) };
    let key = (st.uid, st.revision);
    if let Some((k, target)) = app.ui.transform_panel.selection_edit_target
        && k == key
    {
        return target;
    }
    let document = (st.uid, st.reverts, st.history_restores, st.rollbacks);
    let target = selection_salt(document, &st.selection);
    app.ui.transform_panel.selection_edit_target = Some((key, target));
    target
}

/// Everything `selection` holds, in `document`.
fn selection_salt(document: impl egui::AsIdSalt, selection: &Selection) -> IdSalt {
    IdSalt::new(Some((
        document,
        selection.objects.as_slice(),
        &selection.anchors,
        &selection.segments,
        selection.guides.as_slice(),
        &selection.symbol_part,
        selection.on_path_member,
        &selection.type_paths,
    )))
}

/// The width and height of the box a row reports, along its own sides.
fn sides(row: &TransformRow) -> (f64, f64) {
    let q = row.state.quad;
    ((q[1] - q[0]).hypot(), (q[2] - q[1]).hypot())
}

/// Makes the point the row's pivot sits on the shared reference point.
fn pick_reference(app: &mut VectorcraftApp, row: &TransformRow) {
    if let Some(anchor) = row.state.anchor_of_pivot() {
        app.ui.transform_panel.reference_point = anchor_index(anchor);
    }
}

/// Applies what the fields reported along `path`, one undo step per gesture: `run` gets each edit with the field it came
/// from, how it was made and its phase. A changed link is saved first. On [`EditPath::Preview`] a cancel leaves running
/// a preview its gesture no longer owns ([`discard_unowned_cancel`]).
fn apply_fields(
    app: &mut VectorcraftApp,
    out: &TransformFieldsOutput,
    path: EditPath,
    mut run: impl FnMut(&mut VectorcraftApp, TransformSource, &TransformRow, Intent, Live),
) {
    if let Some(on) = out.linked {
        set_pref(app, "constrainProportions", on);
    }
    let linked = app.session.prefs.constrain_proportions;
    let no_anchors = app.session.active().is_some_and(|st| st.selection.anchors.is_empty());
    for (event, source) in out.events.iter().zip(&out.sources) {
        if path == EditPath::Preview && discard_unowned_cancel(app, event) {
            continue;
        }
        let source = *source;
        let entered = out.submitted.filter(|(field, _)| TransformSource::Field(*field) == source);
        let intent = Intent {
            proportional: linked || entered.is_some_and(|(field, mods)| mods.cmd && matches!(field, TransformField::W | TransformField::H)),
            copy: entered.is_some_and(|(_, mods)| mods.alt) && no_anchors,
        };
        apply_event(app, event, &path, &mut |app, row, live| run(app, source, row, intent, live));
    }
}

/// `object.setBounds` params that give the selection the length `value` along side `key` (`width` or `height`) of
/// its box square to the page, keeping `reference` in place; with `proportional` the other side follows.
pub(crate) fn size_params(reference: &PanelReference, key: &str, value: f64, proportional: bool) -> Value {
    let mut params = json!({"basis": "page", "reference": reference.index, key: value, "proportional": proportional});
    if let Some(origin) = reference.kept_origin() {
        params["origin"] = origin;
    }
    params
}

fn size_preview_key(app: &VectorcraftApp) -> Option<(u64, u64)> {
    let interaction = app.session.active()?.interaction.as_ref()?;
    Some((interaction.id, interaction.revision))
}

/// Continue a size gesture from its original reference. A new or rebased interaction uses the
/// current reference.
fn set_size_live(app: &mut VectorcraftApp, reference: PanelReference, key: &str, value: f64, intent: Intent, live: Live) {
    let preview = size_preview_key(app);
    let reference = match app.ui.transform_panel.gesture_reference {
        Some((of, saved)) if Some(of) == preview => saved,
        _ => reference,
    };
    let mut params = size_params(&reference, key, value, intent.proportional);
    params["copy"] = json!(intent.copy);
    params["clampPreview"] = json!(false);
    live_transform(app, "object.setBounds", params, live);
    app.ui.transform_panel.gesture_reference = size_preview_key(app).filter(|_| live == Live::Dragging).map(|of| (of, reference));
}

/// `object.setBounds` for an edit of X, Y, W or H of the selection's fields, in its phase `live`.
fn set_object_bounds(app: &mut VectorcraftApp, source: TransformSource, row: &TransformRow, intent: Intent, live: Live) {
    let Some(bx) = app.selection_page_box() else { return };
    let reference = panel_reference(app, &bx);
    let (w, h) = sides(row);
    let p = row.state.pivot;
    let (key, value, sized) = match source {
        // While a symbol instance's registration point decides the reference, the locator shows it and
        // takes no pick: one would not move the instance and would wait for the next ordinary selection.
        TransformSource::Reference if symbol_registration(app).is_some() => return,
        TransformSource::Reference => return pick_reference(app, row),
        // `object.setBounds`'s x and y put the reference (the registration point) at the typed place.
        TransformSource::Field(TransformField::X) => ("x", reference.bounds_xy(p.x, 0.0).0, false),
        TransformSource::Field(TransformField::Y) => ("y", reference.bounds_xy(0.0, p.y).1, false),
        TransformSource::Field(TransformField::W) => ("width", w, true),
        TransformSource::Field(TransformField::H) => ("height", h, true),
        _ => return,
    };
    if sized {
        set_size_live(app, reference, key, value, intent, live);
    } else {
        let params = json!({"basis": "page", "reference": reference.index, "copy": intent.copy, key: value});
        live_transform(app, "object.setBounds", params, live);
    }
}

/// The panel's fields of the selection's box square to the page, also when its bounding box is rotated: W/H are the
/// size it takes on the page, X/Y its reference point. With nothing selected they are blank and disabled. `groups`
/// picks the cells shown.
pub(crate) fn object_fields(app: &mut VectorcraftApp, ui: &mut Ui, groups: TransformGroups) {
    let measured = app.selection_page_readout();
    let shown = measured.map(|readout| field_box(app, &OrientedBox::aligned(readout.rect)));
    let (state, start) = shown.map_or((None, Rect::ZERO), |(state, start)| (Some(state), start));
    let target = selection_target(app);
    let fields = fields(app, state, start, groups, false);
    let out = with_hover_wheel(ui, |ui| show_fields(app, ui, fields, target, SizeScope::Selection));
    show_bounds_quality(&out.response, measured.is_some_and(|result| result.approximate));
    apply_fields(app, &out, EditPath::Preview, set_object_bounds);
}

fn show_bounds_quality(response: &egui::Response, approximate: bool) {
    if approximate {
        let _ = response.clone().on_hover_text(tl!("Bounds measurement reached its work limit. The displayed bounds are approximate."));
    }
}

/// One set of the selection's Control bar fields, measured square to the page as `object_fields` does. The output is
/// absent with nothing selected and records the modifiers held when Enter applied a value.
pub(crate) fn object_bar_fields(app: &mut VectorcraftApp, ui: &mut Ui, groups: TransformGroups) -> Option<TransformFieldsOutput> {
    let measured = app.selection_page_readout()?;
    let (state, start) = field_box(app, &OrientedBox::aligned(measured.rect));
    let target = selection_target(app);
    let fields = fields(app, Some(state), start, groups, true).caption_press(LabelPress::Link);
    let out = show_fields(app, ui, fields, target, SizeScope::Selection);
    show_bounds_quality(&out.response, measured.approximate);
    apply_fields(app, &out, EditPath::Preview, set_object_bounds);
    // A click on a caption opens the Transform popover as the Transform link does, or closes it.
    if out.link.is_some() {
        let panel = &mut app.ui.transform_panel;
        panel.popover = !panel.closed_by_press;
    }
    Some(out)
}

/// An angle field with a scrubbable label or icon, a degree value and optional presets.
fn angle_field(
    ui: &mut Ui,
    label: &'static str,
    icon: Option<&'static str>,
    shown: Option<f64>,
    range: RangeInclusive<f64>,
    presets: &[f64],
    target: Option<(u64, u64)>,
) -> Option<NumberOutput> {
    let entries: Vec<Entry<NumberPick>> = presets.iter().map(|v| Entry::new(NumberPick::Number(*v), format!("{v}°"))).collect();
    let side = SideLabel::new().tooltip(label).scrub(true);
    let side = match icon {
        Some(icon) => side.kind(LabelKind::Glyph(GlyphLabel::icon(IconId::new(icon)))),
        None => side,
    };
    Field::new(label)
        .sizing(Sizing::Content)
        .side(side)
        .enabled(shown.is_some())
        .show(ui, |ui, _| {
            let field = NumberField::new(label, Bind::given(Some(shown.unwrap_or(0.0)))).unit("°").commit_decimals(2).range(range.clone());
            let field = if let Some(target) = target { field.edit_target(target) } else { field };
            // No presets: the plain field production's Properties panel shows.
            if presets.is_empty() {
                field.show(ui)
            } else {
                field.step_arrows(StepArrows::Leading).presets(&entries).stepper(stops_stepper(15.0, presets, |v| format!("{v:.2}"))).show(ui)
            }
        })
        .inner
}

/// The angle of the active document's running preview when it turns the selected objects to an absolute angle, as the
/// Rotate field's previews do, in the document and at the revision the field's latest preview left; none when it turns
/// pattern tiles alone. The revision moves on every change to the document or its selection.
fn previewed_angle(app: &VectorcraftApp) -> Option<f64> {
    let st = app.session.active()?;
    let it = st.interaction.as_ref()?;
    let (cmd, params) = it.preview.as_ref()?;
    let (uid, revision) = app.ui.transform_panel.rotate_preview_left?;
    if cmd != "object.rotate" || params["absolute"] != true || params["objects"] == false || uid != st.uid || revision != st.revision {
        return None;
    }
    params["angle"].as_f64()
}

/// Ends the object Rotate field's preview when an edit made elsewhere (automation, another selection) moved the
/// document on from the revision that preview left: the field lets go of the keyboard focus, so further typing does
/// not apply its unfinished value, and the interaction the preview runs in ends, keeping what it shows. The Transform
/// panel and the Properties panel call it before they draw.
pub(super) fn end_interrupted_rotate_preview(app: &mut VectorcraftApp, ui: &Ui) {
    let panel = &mut app.ui.transform_panel;
    let (Some((uid, revision)), Some(target)) = (panel.rotate_preview_left, panel.rotate_edit_target) else { return };
    let current = app.session.active().map(|st| (st.uid, st.revision));
    if current == Some((uid, revision)) || ui.is_sizing_pass() {
        return;
    }
    panel.rotate_preview_left = None;
    let ctx = ui.ctx();
    if focus::is_focused(ctx, target.field) {
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
    }
    if let Some(st) = app.session.active()
        && st.uid == uid
        && st.interaction.as_ref().is_some_and(|interaction| Some(interaction.id) == target.interaction_id)
    {
        end_preview(app, CancelReason::HostChanged);
    }
}

/// The plain field of [`rotate_field`] without its edits, for measuring a row.
pub(crate) fn rotate_field_shape(app: &mut VectorcraftApp, ui: &mut Ui) {
    let angle = app.selection_angle();
    angle_field(ui, tl!("Rotate"), Some("dc-angle"), Some(angle), -360.0..=f64::INFINITY, &[], None);
}

/// Rotate: the angle the selected objects keep ([`VectorcraftApp::selection_angle`]), at which their bounding box
/// stands unless Keep Bounding Box Square to the Page is on. A new value turns the selection to it about the
/// reference point (Alt+Enter turns a copy). While the field's preview runs it shows the previewed angle. With no `presets` the field
/// is plain: no step arrows and no preset list. Returns whether a focus request was accepted.
pub(crate) fn rotate_field(app: &mut VectorcraftApp, ui: &mut Ui, presets: &[f64], focus: bool) -> bool {
    let measured = app.selection_box().is_some();
    let angle = previewed_angle(app).unwrap_or_else(|| app.selection_angle());
    let revision = app.session.active().map(|st| (st.uid, st.revision));
    let target = app.ui.transform_panel.rotate_edit_target.filter(|target| Some(target.revision) == revision).map(|target| target.key).or(revision);
    let shown = measured.then_some(angle);
    let Some(out) = angle_field(ui, tl!("Rotate"), Some("dc-angle"), shown, -360.0..=f64::INFINITY, presets, target) else {
        return false;
    };
    use craft::ui::runtime::focus::{self, FocusTarget};
    let focused = focus && focus::request(ui.ctx(), FocusTarget::Id(out.edit.response.id));
    let copy = out.edit.submit_mods.alt && app.session.active().is_some_and(|st| st.selection.anchors.is_empty());
    let mut apply = |app: &mut VectorcraftApp, a: f64, live| {
        // The angle shown is the preview's while the gesture runs: its release keeps it.
        if a != angle || app.session.in_interaction() {
            let origin = gesture_origin(app);
            live_transform(app, "object.rotate", json!({"angle": a, "absolute": true, "origin": origin, "copy": copy}), live);
            if let Some(st) = app.session.active()
                && let Some(key) = target
            {
                let revision = (st.uid, st.revision);
                let interaction_id = st.interaction.as_ref().map(|interaction| interaction.id);
                let panel = &mut app.ui.transform_panel;
                panel.rotate_preview_left = (live == Live::Dragging && interaction_id.is_some()).then_some(revision);
                panel.rotate_edit_target = Some(RotateFieldTarget { key, revision, field: out.edit.response.id, interaction_id });
            }
        }
    };
    for event in out.edit.events.iter() {
        let panel = &mut app.ui.transform_panel;
        if matches!(event, EditEvent::Cancel { .. })
            && (panel.rotate_edit_target.is_none_or(|target| target.field != out.edit.response.id) || panel.rotate_preview_left.take().is_none())
        {
            continue;
        }
        let cleared_own = matches!(event, EditEvent::Update { id, value: None, .. }
            if app.edit_previews.get(id).is_some_and(|preview| crate::edits::is_open(preview, app)));
        apply_number_event(app, event, &mut apply);
        if cleared_own
            && let Some(st) = app.session.active()
            && let Some(target) = app.ui.transform_panel.rotate_edit_target.as_mut()
            && target.field == out.edit.response.id
        {
            // Keep this draft across its own rollback, while outside edits still change its target.
            target.revision = (st.uid, st.revision);
            target.interaction_id = None;
            app.ui.transform_panel.rotate_preview_left = None;
        }
    }
    if !app.session.in_interaction() {
        app.ui.transform_panel.rotate_preview_left = None;
    }
    focused
}

enum ShearAxis {
    Horizontal,
    Vertical,
}

/// A relative shear field rests at 0°. `object.shear` validates its angles and the status bar shows refusals.
fn shear_field(app: &mut VectorcraftApp, ui: &mut Ui, axis: ShearAxis) {
    let (label, icon, axis) = match axis {
        ShearAxis::Horizontal => (tl!("Shear"), Some("dc-shear"), "horizontal"),
        ShearAxis::Vertical => (tl!("Vertical Shear"), None, "vertical"),
    };
    let shown = app.selection_box().map(|_| 0.0);
    let Some(mut out) = angle_field(ui, label, icon, shown, f64::NEG_INFINITY..=f64::INFINITY, &SHEAR_PRESETS, None) else { return };
    let copy = out.edit.submit_mods.alt && app.session.active().is_some_and(|st| st.selection.anchors.is_empty());
    // Zero clears the field's own preview just as a blank value does. Other gestures keep their previews.
    out.edit.events = out.edit.events.map(|value| value.filter(|angle| *angle != 0.0));
    apply_number(app, &out.edit, |app, a, live| {
        let origin = gesture_origin(app);
        live_transform(app, "object.shear", json!({"angle": a, "axis": axis, "origin": origin, "copy": copy}), live);
    });
}

/// Returns the sorted IDs of the artboards at `indices`.
fn artboard_ids(app: &VectorcraftApp, indices: Vec<usize>) -> Vec<u32> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let mut ids: Vec<u32> = indices.into_iter().filter_map(|i| st.doc.artboards.get(i).map(|a| a.id)).collect();
    ids.sort_unstable();
    ids
}

/// Shows the fields of artboard `index` at `r` about the shared reference point.
fn artboard_form(app: &mut VectorcraftApp, ui: &mut Ui, index: usize, r: Rect, bar: bool) -> TransformFieldsOutput {
    let refi = app.ui.transform_panel.reference_point;
    let mut state = BoxState::from_rect(r);
    state.pivot = craft_geom::reference_point(r, refi);
    let target = document_target(app).zip(app.session.active()).and_then(|(document, st)| {
        let active = st.doc.artboards.get(index)?.id;
        Some((document, active, artboard_ids(app, super::artboards::resized_with(app, index))))
    });
    let scope = artboard_size_scope(app, index);
    let zero = artboard_zero(app);
    let fields = fields(app, Some(state), r, panel_groups(), bar);
    let target = IdSalt::new(target);
    let out = if bar { show_fields(app, ui, fields, target, scope) } else { with_hover_wheel(ui, |ui| show_fields(app, ui, fields, target, scope)) };
    apply_fields(app, &out, EditPath::Preview, |app, source, row, intent, live| {
        let (w, h) = sides(row);
        let p = row.state.pivot;
        let xywh = match source {
            TransformSource::Reference => return pick_reference(app, row),
            TransformSource::Field(TransformField::X) => [Some(p.x), None, None, None],
            TransformSource::Field(TransformField::Y) => [None, Some(p.y), None, None],
            TransformSource::Field(TransformField::W) => [None, None, Some(w), None],
            TransformSource::Field(TransformField::H) => [None, None, None, Some(h)],
            _ => return,
        };
        let opening = !app.session.in_interaction() && matches!(source, TransformSource::Field(TransformField::X | TransformField::Y));
        live_artboard(app, index, refi, xywh, intent.proportional, live);
        if opening {
            // Keep the origin shown when the fields read the first event, including during another field's preview.
            app.ui.transform_panel.gesture_zero = size_preview_key(app).map(|(id, _)| (id, zero));
        }
    });
    out
}

/// The Artboard tool's view of the panel, and the Properties panel's Transform section in Edit Artboards: the reference
/// point, artboard `index`'s position and size at `r` ([`set_artboard`]), and the Constrain Width and Height
/// Proportions link.
pub(crate) fn artboard_fields(app: &mut VectorcraftApp, ui: &mut Ui, index: usize, r: Rect) {
    artboard_form(app, ui, index, r, false);
}

/// The Control bar's form of [`artboard_fields`].
pub(crate) fn artboard_bar_fields(app: &mut VectorcraftApp, ui: &mut Ui, index: usize, r: Rect) -> TransformFieldsOutput {
    artboard_form(app, ui, index, r, true)
}

/// With ruler guides selected and no art: the X of the vertical ones and the Y of the horizontal
/// ones (the least of each; none where no such guide is selected). Angled guides give neither.
pub(crate) fn selected_guides(app: &VectorcraftApp) -> Option<(Option<f64>, Option<f64>)> {
    let st = app.session.active()?;
    if !st.selection.objects.is_empty() || st.selection.guides.is_empty() {
        return None;
    }
    let least = |vertical: bool| {
        st.selection
            .guides
            .iter()
            .filter_map(|i| st.doc.ruler_guide(*i))
            .filter(|g| g.vertical == vertical && g.slant().is_none())
            .map(|g| g.pos)
            .min_by(f64::total_cmp)
    };
    Some((least(true), least(false)))
}

/// The selected ruler guides' view of the panel (#1597), also the Properties panel's Transform
/// section for them: X moves the vertical ones and Y the horizontal ones, together, and Rotate
/// turns them ([`guide_rotate_field`]). X and Y drop an unfinished value when the selection changes.
pub(crate) fn guide_fields(app: &mut VectorcraftApp, ui: &mut Ui, (x, y): (Option<f64>, Option<f64>)) {
    let (lengths, target) = (general_lengths(app), selection_target(app));
    let origin = app.ruler_origin();
    for (label, pos, zero, vertical) in [("X", x, origin.x, true), ("Y", y, origin.y, false)] {
        let edit = Field::new(tl!(label))
            .enabled(pos.is_some())
            .show(ui, |ui, _| {
                with_hover_wheel(ui, |ui| {
                    NumberField::length(tl!(label), Bind::given(pos.map(|p| p - zero)), lengths).edit_target(target).show(ui).edit
                })
            })
            .inner;
        let Some(edit) = edit else { continue };
        apply_edits(app, &edit, EditPath::Scope, |app, v, _| {
            // The guide's place now: every step of a gesture moves it from where the document has it.
            let now = selected_guides(app).and_then(|(x, y)| if vertical { x } else { y });
            if let (Some(v), Some(now)) = (*v, now) {
                let targets: Vec<_> = app.session.active().map_or_else(Vec::new, |st| {
                    st.doc
                        .ruler_guides()
                        .into_iter()
                        .enumerate()
                        .filter(|(_, g)| g.vertical == vertical && g.slant().is_none() && g.id.is_some_and(|id| st.selection.guides.contains(&id)))
                        .map(|(index, g)| (index, g.pos + v + zero - now))
                        .collect()
                });
                // A field value moves its targets together, including when a later guide refuses the move.
                let scope = app.session.begin_undo_scope();
                let error = targets.into_iter().find_map(|(index, pos)| app.run("guide.move", json!({"index": index, "pos": pos})).err());
                if let Some(scope) = scope {
                    app.session.end_undo_scope(scope, error.is_some());
                }
                if let Some(error) = error {
                    app.status(error);
                }
            }
        });
    }
    guide_rotate_field(app, ui, false);
    guide_rotate_field(app, ui, true);
}

/// The line's orientation, counter-clockwise from horizontal. A vertical unoriented line is 90°.
fn selected_guide_angle(app: &VectorcraftApp) -> Option<f64> {
    let st = app.session.active()?;
    let [id] = st.selection.guides.as_slice() else { return None };
    let guide = st.doc.ruler_guide(*id)?;
    let angle = (guide.slant().unwrap_or(if guide.vertical { 90.0 } else { 0.0 }) + 90.0).rem_euclid(180.0) - 90.0;
    Some(if angle == -90.0 { 90.0 } else { angle })
}

/// The selected ruler guides' Rotate field shows 0°; Angle shows a single guide's current orientation and sets it.
/// Either turns the selected guides by the appropriate increment about the
/// center of their lines together, as `object.rotate` does, in one undo step: each stays a ruler guide, at its new
/// angle, running edge to edge. The field drops an unfinished value when its document, content
/// restore counters or selected guide ids change. Only the last committed value in each input frame applies, with
/// no preview while it is typed or dragged. A whole turn, like 0°, changes nothing. A nonzero commit is refused in
/// the status bar while another interaction is open, leaving that interaction's preview running. Cancel leaves any
/// engine interaction running.
/// With Transform Pattern Only chosen in the panel menu the field is off, as guides have no pattern tiles and the
/// guides themselves stay.
fn guide_rotate_field(app: &mut VectorcraftApp, ui: &mut Ui, absolute: bool) {
    let objects = with_pattern_switches(app, json!({}))["objects"] != false;
    let label = if absolute { "Angle" } else { "Rotate" };
    let value = if absolute { selected_guide_angle(app) } else { Some(0.0) };
    let target = app.session.active().map(|st| {
        let mut guides = st.selection.guides.clone();
        guides.sort_unstable();
        ((st.uid, st.reverts, st.history_restores, st.rollbacks), guides)
    });
    let field = Field::new(tl!(label)).sizing(Sizing::Content).enabled(objects && value.is_some());
    let field = if absolute {
        field
    } else {
        field.side(SideLabel::new().tooltip(tl!(label)).scrub(true).kind(LabelKind::Glyph(GlyphLabel::icon(IconId::new("dc-angle")))))
    };
    let out = field
        .show(ui, |ui, _| {
            NumberField::new(tl!(label), Bind::given(value))
                .unit("°")
                .commit_decimals(2)
                .range(-360.0..=f64::INFINITY)
                .edit_target(target.clone())
                .show(ui)
        })
        .inner;
    let Some(out) = out else { return };
    let mut committed = None;
    for event in out.edit.events.iter() {
        match event {
            EditEvent::Commit { after, .. } | EditEvent::Set { after, .. } => {
                committed = Some(*after);
            }
            _ => {}
        }
    }
    let turn = committed.flatten().and_then(|a| {
        if absolute {
            let current = selected_guide_angle(app)?;
            let delta = (a - current + 90.0).rem_euclid(180.0) - 90.0;
            Some(if delta.abs() <= 1e-9 { 0.0 } else { delta })
        } else {
            Some(craft_geom::normalize_deg(a))
        }
    });
    if let Some(a) = turn
        && a != 0.0
    {
        if app.session.in_interaction() {
            app.status("Finish the active edit first.");
        } else if let Err(e) = app.run("object.rotate", with_pattern_switches(app, json!({"angle": a}))) {
            app.status(e);
        }
    }
}

/// The icon of a button that mirrors left to right on the page, with a vertical mirror line.
pub(crate) const FLIP_LEFT_RIGHT_ICON: &str = "dc-flip-left-right";

/// The icon of a button that mirrors top to bottom on the page, with a horizontal mirror line.
pub(crate) const FLIP_TOP_BOTTOM_ICON: &str = "dc-flip-top-bottom";

/// Whether axes turned by `degrees` lie nearer a quarter turn than upright, so that each one runs
/// nearer the other page axis.
pub(crate) fn nearer_quarter_turn(degrees: f64) -> bool {
    let angle = degrees.to_radians();
    angle.sin().abs() > angle.cos().abs()
}

/// The icons of a horizontal and a vertical flip, in that order, made along axes turned by `degrees`.
/// Upright, the horizontal flip mirrors left to right ([`FLIP_LEFT_RIGHT_ICON`]); when the axes are
/// nearer a quarter turn than upright ([`nearer_quarter_turn`]), it mirrors top to bottom on the page
/// and the two icons swap.
pub(crate) fn turned_flip_icons(degrees: f64) -> [&'static str; 2] {
    if nearer_quarter_turn(degrees) { [FLIP_TOP_BOTTOM_ICON, FLIP_LEFT_RIGHT_ICON] } else { [FLIP_LEFT_RIGHT_ICON, FLIP_TOP_BOTTOM_ICON] }
}

/// The flip buttons of the Transform and Properties panels, the left-right one first: each one's
/// command and icon. The flips act along the page's axes, so the icons stay the same while the
/// selection's bounding box is turned.
pub(crate) const FLIP_BUTTONS: [(&str, &str); 2] = [(FLIP_HORIZONTAL, FLIP_LEFT_RIGHT_ICON), (FLIP_VERTICAL, FLIP_TOP_BOTTOM_ICON)];

/// The icon of [`SQUARE_BOX`]: a tilted shape inside an upright box.
pub(crate) const SQUARE_BOX_ICON: &str = "dc-square-bounding-box";

/// The Keep Bounding Box Square to the Page button beside the flips and in the Control bar, which looks
/// pressed while the preference is on.
pub(crate) fn square_box_button(app: &VectorcraftApp, ui: &mut Ui) {
    let on = app.session.prefs.bounding_box_stays_square;
    IconButton::command(IconId::new(SQUARE_BOX_ICON), SQUARE_BOX).label(tl!("Keep Bounding Box Square to the Page")).selected(on).show(ui);
}

/// What the Transform Each controls of the Control bar, the Transform panel and the Properties panel show for a selection
/// of several objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransformEach {
    /// A key object is set that the transform drags can measure by ([`VectorcraftApp::key_object_box`]): the control
    /// shows the switch, on or off.
    Keyed {
        /// Whether the switch is on.
        on: bool,
    },
    /// The selection has no key: the control shows off, as a drag transforms the selection as one, and turning it on makes
    /// this object the key object.
    Unkeyed(vectorcraft_doc::NodeId),
}

impl TransformEach {
    /// What the controls show for the selection. `None`: they do not show.
    pub(crate) fn of(app: &mut VectorcraftApp) -> Option<Self> {
        if app.key_object_box().is_some() {
            return Some(Self::Keyed { on: app.session.prefs.transform_key_object_each });
        }
        app.transform_each_pick().map(Self::Unkeyed)
    }

    /// The controls' tool tip.
    pub(crate) fn tip(self) -> &'static str {
        match self {
            Self::Keyed { .. } => tl!("Transform Each: each selected object turns and scales about its own center"),
            Self::Unkeyed(_) => {
                tl!("Transform Each: each selected object turns and scales about its own center. A click makes the topmost object the key object.")
            }
        }
    }

    /// Turns Transform Each on or off, first making the picked object the key object when there is none. Both steps are
    /// commands, which a recorded action keeps.
    pub(crate) fn turn(self, app: &mut VectorcraftApp, on: bool) {
        let keyed = match self {
            Self::Unkeyed(id) if on => app.run("select.key", json!({ "id": id.0 })).map(drop),
            _ => Ok(()),
        };
        if let Err(e) = keyed.and_then(|()| app.run("object.transformEachByKey", json!({ "on": on })).map(drop)) {
            app.status(e);
        }
    }
}

/// The Transform Each check box of the panel and of the Properties panel's Transform section, shown for the selections
/// that [`TransformEach::of`] names. The Control bar has the same switch as a button, and the Essentials workspace hides
/// that bar.
pub(crate) fn transform_each_check(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(shown) = TransformEach::of(app) else { return };
    let on = shown == TransformEach::Keyed { on: true };
    let out = Checkbox::new(Bind::given(on)).label(tl!("Transform Each")).tooltip(shown.tip()).show(ui);
    apply_edits(app, &out, EditPath::Scope, |app, v, _| shown.turn(app, *v));
}

/// Whether the panel shows the object controls, whose options have two display sizes.
pub(crate) fn has_object_options(app: &VectorcraftApp) -> bool {
    app.session.active().is_some() && tool_artboard(app).is_none() && selected_guides(app).is_none()
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    end_interrupted_rotate_preview(app, ui);
    if app.session.active().is_none() {
        Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        return;
    }
    if let Some((i, r)) = tool_artboard(app) {
        artboard_fields(app, ui, i, r);
        return;
    }
    if let Some(guides) = selected_guides(app) {
        guide_fields(app, ui, guides);
        return;
    }
    object_fields(app, ui, panel_groups());
    Row::new().show(ui, |ui, _| {
        rotate_field(app, ui, &ANGLE_PRESETS, false);
        shear_field(app, ui, ShearAxis::Horizontal);
    });
    shear_field(app, ui, ShearAxis::Vertical);
    Row::new().show(ui, |ui, _| {
        for (flip, icon) in FLIP_BUTTONS {
            IconButton::command(IconId::new(icon), flip).show(ui);
        }
        square_box_button(app, ui);
    });
    transform_each_check(app, ui);
    // Live shape properties (a path with live corners is no shape), ruled off from the fields as the options are.
    if let Some(n) = first_selected(app)
        && let NodeKind::Path { live: Some(live), .. } = &n.kind
        && !matches!(**live, LiveShape::Path { .. })
    {
        Divider::horizontal().show(ui);
        if !live_shape_rows(app, ui, &n, live, true) {
            Text::new(tl!("Shape Properties:")).show(ui);
            Text::new(tl!(n.kind_label())).shade(Shade::Muted).show(ui);
        }
    }
    if part_hidden(app, HIDE_OPTIONS_KEY) {
        return;
    }
    Divider::horizontal().show(ui);
    for check in &OPTION_CHECKS {
        let on = check.is_on(app);
        option_check(app, ui, check.text(), check.key, on);
    }
    pixel_grid_check(app, ui);
}

/// A check box of the boolean preference `key`, shown as `on`.
fn option_check(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, key: &str, on: bool) {
    let out = Checkbox::new(Bind::given(on)).label(label).show(ui);
    apply_edits(app, &out, EditPath::Scope, |app, v, _| set_pref(app, key, *v));
}

/// The selected objects' Align to Pixel Grid: on or off when they agree, `None` when they differ,
/// with whether every one can be aligned (a path that is not a guide and not inside a compound path,
/// or a compound path). `None` with nothing selected.
fn pixel_aligned_state(app: &VectorcraftApp) -> Option<PixelAligned> {
    let st = app.session.active()?;
    let mut nodes = st.selection.objects.iter().filter_map(|id| st.doc.node(*id));
    let first = nodes.next()?;
    let first_value = first.extras().pixel_aligned;
    let in_compound = |n: &Node| st.doc.parent_of(n.id).and_then(|p| st.doc.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }));
    let is_alignable = |n: &Node| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) && !in_compound(n);
    let mut same = true;
    let mut alignable = is_alignable(first);
    for node in nodes {
        same = same && node.extras().pixel_aligned == first_value;
        alignable = alignable && is_alignable(node);
        if !same && !alignable {
            break;
        }
    }
    Some((same.then_some(first_value), alignable))
}

/// [`pixel_aligned_state`], measured once per (document uid, revision)
/// ([`crate::caches::CanvasCache::pixel_aligned`]): the panel reads it every frame, and Select All
/// can select hundreds of thousands of paths.
fn pixel_aligned_shown(app: &mut VectorcraftApp) -> Option<PixelAligned> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision);
    if let Some((k, state)) = app.canvas.pixel_aligned
        && k == key
    {
        return state;
    }
    let state = pixel_aligned_state(app);
    app.canvas.pixel_aligned = Some((key, state));
    state
}

/// The Align to Pixel Grid checkbox (`object.setPixelAligned`): a dash when the selected objects
/// differ, and unavailable unless every selected object can be aligned. A click turns it on for
/// them all, or off when it is on for them all.
fn pixel_grid_check(app: &mut VectorcraftApp, ui: &mut Ui) {
    let (value, alignable) = pixel_aligned_shown(app).unwrap_or((Some(false), false));
    let shown = value.map_or(Mixed::Mixed, Mixed::Same);
    let out = Checkbox::new(Bind::given(shown)).label(tl!("Align to Pixel Grid")).enabled(alignable).show(ui);
    if out.events.iter().next().is_none() {
        return;
    }
    let ids = pixel_aligned_ids(app);
    if let Err(e) = app.run("object.setPixelAligned", json!({"ids": ids, "on": value != Some(true)})) {
        app.status(e);
    }
}

/// The ids of the selected objects that are in the document, for `object.setPixelAligned`: read
/// when the Align to Pixel Grid checkbox is clicked.
fn pixel_aligned_ids(app: &VectorcraftApp) -> Vec<u64> {
    app.session.active().map(|st| st.selection.objects.iter().filter(|id| st.doc.node(**id).is_some()).map(|id| id.0).collect()).unwrap_or_default()
}

/// The Control bar's underlined "Transform" link: a click toggles the Transform panel in a
/// popover under it, as the Stroke link does with the Stroke panel.
pub(crate) fn link(app: &mut VectorcraftApp, ui: &mut Ui) {
    let out = crate::panels::option_link(tl!("Transform")).tooltip(tl!("Transform options")).show(ui);
    popover(app, ui, &out.response);
    crate::chrome::note_popover_opener(app, ui, crate::chrome::BarOpener::Transform);
}

/// The Transform panel in a popover under `opener`, which a click on it toggles: the Control bar's Transform [`link`],
/// and its X:, Y:, W: and H: labels. Its body fills a column at least a dock column wide, so the fields fill that width
/// with their labels beside them when nothing below them sets the width, as with the Artboard tool (#11163). It shows
/// its options whatever the panel's Hide Options says ([`popup_view`]).
pub(crate) fn popover(app: &mut VectorcraftApp, ui: &mut Ui, opener: &egui::Response) {
    // The popover's body edits the app, so the open flag is held apart from it for the pass.
    let mut open = app.ui.transform_panel.popover;
    if opener.clicked() {
        open = !open;
    }
    let shown = Popover::new(tl!("Transform"), Bind::bound(&mut open)).opened_by(opener).show(ui, |ui, _| {
        Stack::new().fill_width().least_width(LeastWidth::DockColumn).show(ui, |ui, _| popup_view::show(app, ui, show));
    });
    let clicking = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
    let panel = &mut app.ui.transform_panel;
    panel.closed_by_press = shown.output.closed == Some(CloseReason::Outside) || (panel.closed_by_press && clicking);
    panel.popover = open;
}

/// Set a boolean preference (through `prefs.set`, as agents do) and return the command's result.
fn pref(app: &mut VectorcraftApp, key: &str, value: Value) -> Result<Value, String> {
    app.run("prefs.set", json!({ "key": key, "value": value }))
}

/// Toggle a boolean preference (through `prefs.set`, as agents do).
pub fn set_pref(app: &mut VectorcraftApp, key: &str, on: bool) {
    if let Err(e) = pref(app, key, json!(on)) {
        app.status(e);
    }
}

/// Show on Shape Creation (`showOnShapeCreation`): after a shape was drawn
/// ([`vectorcraft_engine::Session::take_shape_drawn`]), the Transform panel shows as Window ›
/// Transform shows it, unless it can be seen already. In Presentation Mode, or with the option off,
/// the panels stay as they are. Called once per frame, after the canvas and the dialogs; a frame
/// that shows the panel asks `ctx` for another, which draws it.
pub fn show_on_shape_creation(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let drawn = app.session.take_shape_drawn();
    if !drawn || !app.session.prefs.show_on_shape_creation || app.ui.screen_mode >= 3 || visible(app, "transform") {
        return;
    }
    match app.run("window.panel", json!({ "panel": "transform" })) {
        Ok(_) => ctx.request_repaint(),
        Err(e) => app.status(e),
    }
}

/// The panel menu's rows, including percentage scaling, flips, and the panel's transform preferences.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    let row = |id: &str| PanelRow::Command(CommandRef::new(id));
    let mut rows = vec![
        row(HIDE_OPTIONS),
        row(SHOW_ON_SHAPE_CREATION),
        PanelRow::Separator,
        row(SCALE_PERCENTAGE),
        row(FLIP_HORIZONTAL),
        row(FLIP_VERTICAL),
        PanelRow::Separator,
        row(SCALE_STROKES),
        row(TYPE_GLYPH_BOUNDS),
        row(ALIGN_NEW_OBJECTS),
        PanelRow::Separator,
    ];
    rows.extend(PATTERN_MODES.iter().map(|(_, id)| row(id)));
    rows.push(PanelRow::Separator);
    rows.push(row(REGISTRATION_POINT));
    rows
}

/// The menu rows' checks, titles and enabled states for this frame.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let prefs = &app.session.prefs;
    let has = super::selection_len(app) > 0;
    let mut set = |id: &str, state: CommandState| states.set(CommandRef::new(id), state);
    let title = if part_hidden(app, HIDE_OPTIONS_KEY) { tl!("Show Options") } else { tl!("Hide Options") };
    set(HIDE_OPTIONS, CommandState::new().title(title));
    set(SHOW_ON_SHAPE_CREATION, CommandState::new().title(tl!("Show on Shape Creation")).checked(prefs.show_on_shape_creation));
    set(SCALE_PERCENTAGE, CommandState::new().title(tl!("Scale by Percentage…")).enabled(has));
    set(FLIP_HORIZONTAL, CommandState::new().title(tl!("Flip Horizontal")).enabled(has));
    set(FLIP_VERTICAL, CommandState::new().title(tl!("Flip Vertical")).enabled(has));
    for check in &OPTION_CHECKS {
        set(check.command, CommandState::new().title(check.text()).checked(check.is_on(app)));
    }
    set(TYPE_GLYPH_BOUNDS, CommandState::new().title(tl!("Measure Type by Glyph Bounds")).checked(prefs.type_glyph_bounds));
    let align_new = app.session.active().map(|st| st.doc.setup.align_new_objects_to_pixel_grid);
    set(
        ALIGN_NEW_OBJECTS,
        CommandState::new().title(tl!("Align New Objects to Pixel Grid")).enabled(align_new.is_some()).checked(align_new == Some(true)),
    );
    let current = pattern_mode(app);
    for ((value, id), title) in PATTERN_MODES.into_iter().zip([tl!("Transform Object Only"), tl!("Transform Pattern Only"), tl!("Transform Both")]) {
        set(id, CommandState::new().title(title).checked(value == current));
    }
    set(REGISTRATION_POINT, CommandState::new().title(tl!("Use Registration Point for Symbol")).checked(prefs.use_registration_point_for_symbol));
}

/// Runs the panel menu row `id`; `None` for an id that is not one of its rows. An error is also shown in the status bar.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let result = menu_command(app, id, params)?;
    if let Err(e) = &result {
        app.status(e.clone());
    }
    Some(result)
}

/// The command a menu row runs. The flips take `basis` as `object.reflect` does: `"page"`, the default, or `"box"`.
fn menu_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if let Some((value, _)) = PATTERN_MODES.iter().find(|(_, row)| *row == id) {
        return Some(pref(app, "transformPanelPatterns", json!(value)));
    }
    if let Some(check) = OPTION_CHECKS.iter().find(|check| check.command == id) {
        let on = check.is_on(app);
        return Some(pref(app, check.key, json!(!on)));
    }
    let prefs = &app.session.prefs;
    let toggle = match id {
        SHOW_ON_SHAPE_CREATION => Some(("showOnShapeCreation", prefs.show_on_shape_creation)),
        TYPE_GLYPH_BOUNDS => Some(("typeGlyphBounds", prefs.type_glyph_bounds)),
        REGISTRATION_POINT => Some(("useRegistrationPointForSymbol", prefs.use_registration_point_for_symbol)),
        _ => None,
    };
    if let Some((key, on)) = toggle {
        return Some(pref(app, key, json!(!on)));
    }
    Some(match id {
        HIDE_OPTIONS => {
            let hidden = part_hidden(app, HIDE_OPTIONS_KEY);
            set_part_hidden(app, HIDE_OPTIONS_KEY, !hidden);
            Ok(Value::Null)
        }
        SCALE_PERCENTAGE => {
            if app.ui_ctx.is_none() {
                return Some(Err(tl!("No window").to_string()));
            }
            if app.selection_box().is_none() {
                return Some(Err(tl!("Nothing selected").to_string()));
            }
            crate::dialogs::transform::open_with_origin(app, crate::dialogs::transform::Kind::Scale, |app| Some(app.page_reference_origin()));
            Ok(json!({"dialog": "object.scale"}))
        }
        // The flips mirror across the panel's reference point, on the box that `basis` names.
        FLIP_HORIZONTAL | FLIP_VERTICAL => {
            let axis = if id == FLIP_HORIZONTAL { "vertical" } else { "horizontal" };
            let basis = params.get("basis").filter(|b| !b.is_null()).cloned().unwrap_or_else(|| json!("page"));
            let origin = if basis == "box" { kept_reference_origin(app) } else { page_reference_origin(app) };
            try_transform(app, "object.reflect", json!({"axis": axis, "origin": origin, "basis": basis}))
        }
        ALIGN_NEW_OBJECTS => match app.session.active().map(|st| st.doc.setup.align_new_objects_to_pixel_grid) {
            Some(on) => app.run("document.setup", json!({"alignNewObjectsToPixelGrid": !on})),
            None => Err("No document".to_string()),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
