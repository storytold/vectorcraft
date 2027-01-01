//! The rulers of a canvas body: what they read (units, zero point) and the document edits their
//! gestures make (guides dragged out of a strip, the zero point dragged out of the corner).

use craft::behavior::{Axis, CanvasView, EditEvent, GesturePhase, Mixed, RulerUnits, TickLabels, Ticks};
use craft::ui::canvas::{CanvasRulers, GuideDrag, LABEL_STEP_MIN, RulerText, Rulers, RulersOutput};
use craft::ui::contract::{Bind, Entry};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft_geom::{Point, Vec2};
use egui::{Context, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, RulerTicks};
pub(crate) use vectorcraft_ui_dialogs::canvas::rulers::length_decimals;
pub(crate) use vectorcraft_ui_dialogs::lengths::{bare_unit, general_lengths, lengths, unit_kind};

use super::BodyKind;
use crate::VectorcraftApp;
use crate::doc_windows::Win;

#[cfg(test)]
mod tests;

/// The units a right click on the rulers offers, in the order of the document's units.
const UNITS: [UnitKind; Unit::ALL.len()] = [
    UnitKind::Points,
    UnitKind::Picas,
    UnitKind::Inches,
    UnitKind::Millimetres,
    UnitKind::Centimetres,
    UnitKind::Pixels,
    UnitKind::FeetInches,
    UnitKind::Metres,
    UnitKind::Yards,
    UnitKind::Feet,
];

/// The document unit a ruler menu row stands for. Searched from the end so Feet, not Feet-Inches, answers Feet.
pub(crate) fn unit_of(kind: UnitKind) -> Option<Unit> {
    Unit::ALL.iter().rev().copied().find(|unit| unit_kind(*unit) == kind)
}

/// The units the rulers' menu lists.
pub(crate) fn units() -> &'static [UnitKind] {
    &UNITS
}

/// The same choices on W and H, named as in the document's Units list.
pub(crate) fn size_units() -> Vec<Entry<UnitKind>> {
    Unit::ALL.into_iter().map(|unit| Entry::new(unit_kind(unit), tl!(unit.label()))).collect()
}

/// The Units ▸ Type unit as the lengths type fields show.
pub(crate) fn type_lengths(app: &VectorcraftApp) -> LengthUnits {
    lengths(app, app.session.type_unit())
}

/// The Units ▸ Stroke unit as the lengths stroke fields show.
pub(crate) fn stroke_lengths(app: &VectorcraftApp) -> LengthUnits {
    lengths(app, app.session.stroke_unit())
}

/// One axis counting `unit`, `per_doc` of its units to a document point, labelled with the signed position.
fn axis(unit: Unit, per_doc: f64) -> RulerText {
    RulerText::new(RulerUnits::new(per_doc, Ticks::decimal(unit == Unit::Pixels)).with_labels(TickLabels::Signed), unit_kind(unit))
}

/// An axis of a length field, measured in `unit` against the document's points.
pub(crate) fn length_axis(unit: Unit) -> RulerText {
    axis(unit, 1.0 / unit.points())
}

/// Both axes in the General unit, from the ruler origin.
fn document(app: &VectorcraftApp) -> (RulerText, RulerText, Point) {
    let text = length_axis(app.session.general_unit());
    (text, text, app.ruler_origin())
}

/// The rulers of the document's General unit, for the fields that count positions as the rulers do.
pub(crate) fn general_rulers(app: &VectorcraftApp) -> CanvasRulers {
    let (x, y, zero) = document(app);
    CanvasRulers::new(x, y, zero)
}

/// What this window's rulers count: its artboard in video pixels from its top-left corner with Video Rulers on (a pixel
/// as wide as the artboard's Video Ruler Pixel Aspect Ratio, a point tall), else the General unit from the ruler
/// origin.
pub(super) fn coordinates(app: &VectorcraftApp, win: Win) -> (Unit, f64, Point) {
    let document = app.session.documents().get(win.0).map(|st| &st.doc);
    let artboard = crate::doc_windows::view(app, win).map_or(0, |view| view.artboard);
    let board = app.ui.view.video_rulers.then(|| {
        if crate::doc_windows::current(app) == Some(win) && app.session.tool_id() == "artboard" {
            crate::dialogs::artboard_options::active_index(app)
        } else {
            artboard
        }
    });
    match board.and_then(|i| document?.artboards.get(i)) {
        Some(ab) => {
            // A ratio read from a file may be anything.
            let ratio = if ab.video_ruler_pixel_aspect_ratio.is_finite() && ab.video_ruler_pixel_aspect_ratio > 0.0 {
                ab.video_ruler_pixel_aspect_ratio
            } else {
                1.0
            };
            (Unit::Pixels, ratio, Point::new(ab.rect.x0, ab.rect.y0))
        }
        None => {
            let unit = app
                .session
                .unit_overrides
                .get(vectorcraft_engine::units::Measure::General)
                .unwrap_or_else(|| document.map_or_else(|| app.session.general_unit(), |doc| doc.units));
            (unit, 1.0, document.map_or(Point::ZERO, |doc| doc.ruler_origin_for(artboard)))
        }
    }
}

#[cfg(test)]
fn scales(app: &VectorcraftApp) -> (RulerText, RulerText, Point) {
    texts(app, crate::doc_windows::current(app).unwrap_or((0, 1)))
}

/// The rulers' text for `Canvas::rulers`: the x axis, the y axis and the zero point of the window's document.
pub(crate) fn texts(app: &VectorcraftApp, win: Win) -> (RulerText, RulerText, Point) {
    let (unit, pixel_aspect, origin) = coordinates(app, win);
    (axis(unit, 1.0 / (unit.points() * pixel_aspect)), axis(unit, 1.0 / unit.points()), origin)
}

/// The ticks the current window's video rulers draw at `zoom` (screen points per document point), for the tools; none
/// with Video Rulers off.
pub(crate) fn video_ticks(app: &VectorcraftApp, zoom: f64) -> Option<RulerTicks> {
    if !app.ui.view.video_rulers {
        return None;
    }
    let (x, y, zero) = texts(app, crate::doc_windows::current(app)?);
    let spacing = |text: RulerText| {
        let (step, subdivisions) = text.units.step(zoom, LABEL_STEP_MIN);
        step / f64::from(subdivisions) / text.units.per_doc
    };
    Some(RulerTicks { zero, spacing: Vec2::new(spacing(x), spacing(y)) })
}

/// The rulers are hidden: a zero-point drag they were showing for ends, so its snapping guides do not stay.
pub(super) fn hidden(app: &mut VectorcraftApp, ctx: &Context) {
    set_drag(ctx, ZERO, None);
    app.session.end_ruler_origin_drag();
}

/// The strips of a body's rulers, counting from `zero`. A pane's strips only paint. The zero point is given: the
/// document keeps it, and a drag edits it once, at its release ([`apply`]).
pub(super) fn strips<'a>(zero: Point, kind: BodyKind) -> Rulers<'a> {
    Rulers::new(tl!("Rulers"), Bind::given(zero)).units(units()).interactive(kind == BodyKind::Live)
}

/// The part of a canvas's `area` inside its rulers, where it draws the view.
pub(super) fn inside(ui: &Ui, area: egui::Rect) -> egui::Rect {
    let (_, _, corner) = Rulers::strips(ui, area);
    egui::Rect::from_min_max(corner.max, area.max)
}

/// A drag in progress, kept between passes: what it started in, and whether it no longer counts.
#[derive(Clone, Copy)]
struct Drag {
    /// The document it started in (`Document::uid`).
    doc: Option<u64>,
    /// Whether View › Trim View was on when it started.
    trim_view: bool,
    /// Latched when it stopped counting: it makes nothing, whatever follows.
    cancelled: bool,
}

/// The key of the zero-point drag's state.
const ZERO: &str = "ruler-zero-drag";
/// The key of the guide drag's state.
const GUIDE: &str = "ruler-guide-drag";

impl Drag {
    fn begin(app: &VectorcraftApp) -> Self {
        Self { doc: app.session.active().map(|d| d.uid), trim_view: app.ui.view.trim_view, cancelled: false }
    }

    /// Whether the drag can no longer edit: cancelled, or the document or Trim View changed since it began.
    fn stale(&self, app: &VectorcraftApp) -> bool {
        self.cancelled || self.doc != app.session.active().map(|d| d.uid) || self.trim_view != app.ui.view.trim_view
    }
}

fn drag_state(ctx: &Context, key: &str) -> Option<Drag> {
    ctx.data(|d| d.get_temp::<Drag>(egui::Id::unique(key)))
}

fn set_drag(ctx: &Context, key: &str, state: Option<Drag>) {
    let id = egui::Id::unique(key);
    ctx.data_mut(|d| match state {
        Some(state) => {
            d.insert_temp(id, state);
        }
        None => d.remove::<Drag>(id),
    });
}

/// Runs a command; a failure is shown in the status line.
fn run(app: &mut VectorcraftApp, command: &str, params: Value) {
    if let Err(e) = app.run(command, params) {
        app.status(e.to_string());
    }
}

/// The artboard the zero point belongs to.
fn active_artboard(app: &VectorcraftApp) -> usize {
    app.view().map_or(0, |v| v.artboard)
}

/// Applies what a live body's rulers reported in its pass. `snapped`: they asked [`snap_zero`] in it.
pub(super) fn apply(app: &mut VectorcraftApp, ui: &Ui, out: &RulersOutput, snapped: bool) {
    if let Some(drag) = &out.guide {
        guide(app, ui, drag);
    }
    for event in out.zero.events.iter() {
        match event {
            EditEvent::Begin { .. } => zero_begin(app, ui),
            EditEvent::Update { .. } => zero_update(app, ui),
            // A release over the corner moves nothing. One snapped to where the shown zero point was still sets the
            // document's: with Video Rulers on, the shown one is the artboard's corner.
            EditEvent::Commit { before: Mixed::Same(start), after, .. } if start == after && !snapped => zero_cancel(app, ui),
            EditEvent::Commit { after, .. } => zero_commit(app, ui, *after),
            EditEvent::Cancel { .. } => zero_cancel(app, ui),
            EditEvent::Set { after, .. } => zero_set(app, *after),
            _ => {}
        }
    }
    if !snapped && drag_state(ui.ctx(), ZERO).is_some() && !ui.input(|i| i.pointer.primary_down()) {
        // The button went up with no release or cancel reported (the canvas it began on is gone).
        zero_cancel(app, ui);
    }
    if let Some(unit) = out.unit_picked.and_then(unit_of)
        && let Err(e) = crate::workspaces::options::pick_general_unit(app, unit)
    {
        app.status(e);
    }
}

fn zero_begin(app: &mut VectorcraftApp, ui: &Ui) {
    set_drag(ui.ctx(), ZERO, Some(Drag::begin(app)));
}

/// Whether the zero-point drag still counts. One that went stale is latched so, and its snapping guides go.
fn zero_live(app: &mut VectorcraftApp, ctx: &Context) -> bool {
    // The rulers ask for the snapped point before they report the drag's start.
    let Some(mut state) = drag_state(ctx, ZERO) else { return true };
    if !state.stale(app) {
        return true;
    }
    state.cancelled = true;
    set_drag(ctx, ZERO, Some(state));
    app.session.end_ruler_origin_drag();
    false
}

/// Where the zero point dragged to `at` goes, snapped as a drawn point is, for the rulers' lines, readout and release
/// (`Rulers::origin_snap`); the engine shows what it snapped to. `view` is the canvas's in this pass, which the app's
/// takes only after the canvas: it sets which art is a target and how near one pulls. Nothing is edited before the
/// release.
pub(super) fn snap_zero(app: &mut VectorcraftApp, ctx: &Context, at: Point, view: &CanvasView) -> Point {
    if !zero_live(app, ctx) {
        return at;
    }
    let view = app.view_info_on(view);
    app.session.ruler_origin_drag(Some(at), view).unwrap_or(at)
}

/// The rulers did not ask [`snap_zero`] in this pass: a zero-point drag still running is over the corner, back at its
/// start, or ends in this pass. The guides of what it snapped to before go, ahead of the body that paints them; dragged
/// out again, it gathers its targets anew.
pub(super) fn drop_zero_guides(app: &mut VectorcraftApp, ctx: &Context) {
    if drag_state(ctx, ZERO).is_some() && zero_live(app, ctx) {
        app.session.end_ruler_origin_drag();
    }
}

/// The zero point moved: the drag is remembered, or latched when it no longer counts.
fn zero_update(app: &mut VectorcraftApp, ui: &Ui) {
    if drag_state(ui.ctx(), ZERO).is_none() {
        zero_begin(app, ui);
    }
    zero_live(app, ui.ctx());
}

/// The release: the one edit of the drag, at the point [`snap_zero`] gave the rulers. Dropped where the document's origin
/// already is, it runs no command; a stored origin out of range, which the rulers show elsewhere, is replaced.
fn zero_commit(app: &mut VectorcraftApp, ui: &Ui, at: Point) {
    let live = zero_live(app, ui.ctx());
    zero_cancel(app, ui);
    let artboard = active_artboard(app);
    let stored = app.session.active().map(|d| d.doc.stored_ruler_origin_for(artboard));
    if live && stored != Some(at) {
        run(app, "document.setRulerOrigin", json!({"x": at.x, "y": at.y, "artboard": artboard}));
    }
}

/// The drag ends with no edit of its own: its state and its snapping guides go.
fn zero_cancel(app: &mut VectorcraftApp, ui: &Ui) {
    set_drag(ui.ctx(), ZERO, None);
    app.session.end_ruler_origin_drag();
}

/// A zero point set in one step: the document's origin is the reset, any other point a nudge.
fn zero_set(app: &mut VectorcraftApp, at: Point) {
    let artboard = active_artboard(app);
    if at == Point::ZERO {
        run(app, "document.resetRulerOrigin", json!({ "artboard": artboard }));
    } else {
        run(app, "document.setRulerOrigin", json!({"x": at.x, "y": at.y, "artboard": artboard}));
    }
}

/// Sends the engine one event of the guide being dragged out of a strip, a guide along `vertical` at `at` (document
/// units across it; none off the canvas).
fn engine_guide(app: &mut VectorcraftApp, vertical: bool, kind: PointerKind, at: Option<f64>, mods: Mods) {
    let pos = at.map_or(Point::ZERO, |a| if vertical { Point::new(a, 0.0) } else { Point::new(0.0, a) });
    let ev = PointerEvent { kind, pos, mods, backquote: false, pressure: 1.0, pen: None };
    if at.is_some() {
        // The new guide shows even if guides were hidden.
        app.ui.view.guides = true;
    }
    let view = app.view_info();
    if let Err(e) = app.session.ruler_guide(vertical, &ev, at.is_some(), view) {
        app.status(e.to_string());
    }
}

/// One pass of the guide a strip is placing. Trim View hides guides (#8363), so a drag it is on for at any point makes
/// none, and stays cancelled until it ends. A `Commit` with no drag running is a strip's double press: one guide
/// where it was pressed, one undo step.
pub(crate) fn guide(app: &mut VectorcraftApp, ui: &Ui, drag: &GuideDrag) {
    let vertical = matches!(drag.along, Axis::Y);
    let mut state = match drag.phase {
        GesturePhase::Begin => Drag::begin(app),
        _ => drag_state(ui.ctx(), GUIDE).unwrap_or_else(|| Drag::begin(app)),
    };
    if app.ui.view.trim_view && !state.cancelled {
        state.cancelled = true;
        app.status(crate::menus::TRIM_VIEW_HIDES.to_string());
    }
    let running = app.session.ruler_guide_dragging();
    // The framework already turned the axis with Alt, so the engine is not given Alt to turn it again.
    let mods = Mods { shift: drag.mods.shift, alt: false, cmd: drag.mods.cmd, ctrl: drag.mods.ctrl, space: false };
    if state.cancelled {
        // A guide already dragged ends as a release off the canvas does: no guide, no undo step.
        if running {
            engine_guide(app, vertical, PointerKind::Up, None, Mods::default());
        }
    } else {
        match drag.phase {
            GesturePhase::Commit if !running => {
                if let Some(pos) = drag.at {
                    let mut params = json!({"vertical": vertical, "pos": pos});
                    if let Some(ab) = app.session.ruler_guide_artboard() {
                        params["artboard"] = json!(ab);
                    }
                    app.ui.view.guides = true;
                    run(app, "guide.add", params);
                }
            }
            GesturePhase::Commit => engine_guide(app, vertical, PointerKind::Up, drag.at, mods),
            GesturePhase::Cancel => engine_guide(app, vertical, PointerKind::Up, None, mods),
            _ => engine_guide(app, vertical, PointerKind::Drag, drag.at, mods),
        }
    }
    let ends = matches!(drag.phase, GesturePhase::Commit | GesturePhase::Cancel);
    set_drag(ui.ctx(), GUIDE, (!ends).then_some(state));
}
