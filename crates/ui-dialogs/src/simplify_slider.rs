//! Object › Path › Simplify's slider: a popover under the selection with Auto-Simplify, a slider from
//! the fewest anchor points (left) to the closest fit to the original (right), and More Options,
//! which opens the Simplify dialog at the slider's tolerance. While the strip is open, the canvas
//! previews `object.path.simplify {level}`; Enter or a click outside the strip keeps the result as
//! one undo step, and Escape puts the paths back. The slider opens at Auto-Simplify's level for
//! the selection (`vectorcraft_engine::auto_simplify_level`), so the canvas first shows the
//! auto-simplified paths, as the Simplify help page describes
//! (https://helpx.adobe.com/illustrator/desktop/draw-shapes-and-paths/modify-paths/manually-simplify-paths.html).
//! `craft_pathops::simplify_level_tolerance` maps levels to tolerances.
//!
//! The strip ([`Strip`]) is shared with Object › Path › Smooth's slider (`smooth_slider`) through
//! [`StripKind`]. The canvas body calls [`show`] once per frame.

// PLAN: the framework paths below (`craft_ui_widgets`, `craft_ui_contract`, `craft_behavior`) and
// `LivePreview`'s module are assumed; no app file imports them yet.
use craft::automation::dialogs::MAX_DIALOG_FIELDS;
use craft::automation::protocol::Params;
use craft::behavior::overlay::{Align, Side};
use craft::behavior::{CanvasView, IconId};
use craft::ui::buttons::IconButton;
use craft::ui::contract::overlay::{Anchor, Dismiss, Outside, Place};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::dialog_id;
use craft::ui::display::{Icon, Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::popover::Popover;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::focus::Initial;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::value_drag::Slider;
use craft_geom::Rect;
use egui::{Pos2, Rect as ScreenRect};
use serde_json::{Value, json};
use vectorcraft_engine::{SIMPLIFY_LEVEL, SMOOTH_AUTO_LEVEL, auto_simplify_level, simplify_level_tolerance};

use super::preview::LivePreview;
use crate::VectorcraftApp;

/// Which command a slider strip previews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripKind {
    /// Object › Path › Simplify.
    Simplify,
    /// Object › Path › Smooth.
    Smooth,
}

impl StripKind {
    /// The command previewed.
    fn cmd(self) -> &'static str {
        match self {
            StripKind::Simplify => "object.path.simplify",
            StripKind::Smooth => "object.path.smooth",
        }
    }

    /// The undo step's name, and the slider's.
    fn label(self) -> &'static str {
        match self {
            StripKind::Simplify => "Simplify",
            StripKind::Smooth => "Smooth",
        }
    }

    /// The auto button's tip.
    fn auto_tip(self) -> &'static str {
        match self {
            StripKind::Simplify => "Auto-Simplify",
            StripKind::Smooth => "Auto-Smooth",
        }
    }

    /// Whether the strip has a More Options button.
    fn has_more_options(self) -> bool {
        self == StripKind::Simplify
    }

    /// The level when no number is available.
    fn default_level(self) -> f64 {
        match self {
            StripKind::Simplify => SIMPLIFY_LEVEL,
            StripKind::Smooth => SMOOTH_AUTO_LEVEL,
        }
    }

    /// The dialog key `ui.inspect` lists the strip under, which `ui.dialog.set`, `ui.dialog.confirm` and
    /// `ui.dialog.cancel` take as `dialog`.
    pub(crate) fn key(self) -> &'static str {
        match self {
            StripKind::Simplify => "simplifySlider",
            StripKind::Smooth => "smoothSlider",
        }
    }

    /// The id `ui.inspect` lists the strip under: the one a hosted dialog with the same key has, as a decimal string.
    fn id(self) -> String {
        dialog_id(self.key()).value().to_string()
    }
}

/// An open slider strip: the level the canvas previews, the selection's bounds from before any
/// preview (where the strip hangs), and the preview itself.
pub struct Strip {
    /// Which command the strip previews.
    pub kind: StripKind,
    /// The drawing whose selection and preview the strip uses.
    document: Option<(u64, u64)>,
    /// The slider's value, 0 to 100.
    pub level: f64,
    /// The selection's document bounds when the strip opened, so the strip stays put while the
    /// preview changes the paths.
    pub bounds: Option<Rect>,
    /// Screen-space offset applied by dragging the strip's move grip.
    pub drag_offset: egui::Vec2,
    /// Whether the popover is open.
    pub open: bool,
    /// The level the auto button picked: while the slider stays there, the canvas previews `{auto: true}`.
    pub auto: Option<f64>,
    /// The canvas preview of `kind`'s command.
    pub preview: LivePreview,
}

impl Strip {
    fn in_source(&self, app: &VectorcraftApp) -> bool {
        self.document == app.session().active().map(|doc| (doc.uid, doc.reverts))
    }

    /// Rolls back the edit the strip's preview began, also when its last preview was refused and nothing shows.
    /// An edit that replaced the preview or began after canceling it stays in progress.
    fn cancel(self, app: &mut VectorcraftApp) {
        if self.in_source(app)
            && app.session().active().and_then(|doc| doc.interaction.as_ref()).is_some_and(|it| match &it.preview {
                Some((cmd, _)) => cmd == self.kind.cmd(),
                None => !app.session().interaction_joined_by_tool(),
            })
        {
            self.preview.cancel(app);
        }
    }

    /// The slider's level, a whole number from 0 to 100.
    fn level(&self) -> f64 {
        if self.level.is_finite() { self.level.round().clamp(0.0, 100.0) } else { self.kind.default_level() }
    }

    fn params(&self) -> Value {
        match self.auto {
            Some(level) if level == self.level() => json!({ "auto": true }),
            _ => json!({ "level": self.level() }),
        }
    }
}

/// The level a strip of `kind` opens at: Auto-Simplify's for the selection (or [`SIMPLIFY_LEVEL`]
/// without a document), or `0` (minimum smoothing, untouched) for Smooth.
pub fn opening_level(app: &VectorcraftApp, kind: StripKind) -> f64 {
    match kind {
        StripKind::Simplify => auto_simplify_level(app.session()).unwrap_or(SIMPLIFY_LEVEL),
        StripKind::Smooth => 0.0,
    }
}

/// Opens the strip of `kind`, replacing (and cancelling the preview of) one that is open.
pub fn open(app: &mut VectorcraftApp, kind: StripKind) {
    if let Some(old) = app.open_dialogs_mut().strip.take() {
        old.cancel(app);
    }
    let strip = Strip {
        kind,
        document: app.session().active().map(|doc| (doc.uid, doc.reverts)),
        level: opening_level(app, kind),
        bounds: app.selection_bounds(),
        drag_offset: egui::Vec2::ZERO,
        open: true,
        auto: None,
        preview: LivePreview::default(),
    };
    app.open_dialogs_mut().strip = Some(strip);
}

/// Whether the Simplify slider is open.
pub fn showing(app: &VectorcraftApp) -> bool {
    showing_of(app, StripKind::Simplify)
}

/// Whether the strip of `kind` is open.
pub fn showing_of(app: &VectorcraftApp, kind: StripKind) -> bool {
    app.open_dialogs().strip.as_ref().is_some_and(|s| s.kind == kind)
}

/// The error of a UI command whose strip is not open.
fn not_open(kind: StripKind) -> String {
    format!("the {} slider is not open", kind.label())
}

/// Auto-Simplify (`ui.simplifyAuto`): the open slider moves to the level `object.path.simplify
/// {auto: true}` picks for the selection, and the canvas previews it → {level}.
pub fn auto(app: &mut VectorcraftApp) -> Result<Value, String> {
    auto_of(app, StripKind::Simplify)
}

/// The auto button of the strip of `kind`.
pub fn auto_of(app: &mut VectorcraftApp, kind: StripKind) -> Result<Value, String> {
    if !showing_of(app, kind) {
        return Err(not_open(kind));
    }
    let Some(mut strip) = app.open_dialogs_mut().strip.take() else { return Err(not_open(kind)) };
    if !strip.in_source(app) {
        return Err(not_open(kind));
    }
    let params = json!({ "auto": true });
    let answer = strip.preview.run(app, true, kind.label(), kind.cmd(), &params);
    let shown = app
        .session()
        .active()
        .and_then(|doc| doc.interaction.as_ref()?.preview.as_ref())
        .is_some_and(|(cmd, showing)| cmd == kind.cmd() && showing == &params);
    let result = match answer {
        Some(Ok(v)) => {
            strip.level = v["level"].as_f64().unwrap_or(kind.default_level());
            strip.auto = Some(strip.level());
            Ok(json!({ "level": strip.level() }))
        }
        Some(Err(e)) => Err(e),
        None if shown => Ok(json!({ "level": strip.level() })),
        None => Err(tl!("Finish the active edit first.").to_owned()),
    };
    app.open_dialogs_mut().strip = Some(strip);
    result
}

/// More Options (`ui.simplifyMoreOptions`): the Simplify dialog takes the slider's place, at the
/// slider's tolerance → {tolerance}.
pub fn more_options(app: &mut VectorcraftApp) -> Result<Value, String> {
    if !showing_of(app, StripKind::Simplify) {
        return Err(not_open(StripKind::Simplify));
    }
    let Some(strip) = app.open_dialogs_mut().strip.take() else { return Err(not_open(StripKind::Simplify)) };
    if !strip.in_source(app) {
        return Err(not_open(StripKind::Simplify));
    }
    let tolerance = simplify_level_tolerance(strip.level());
    strip.cancel(app);
    app.open_simplify_options(tolerance);
    Ok(json!({ "tolerance": tolerance }))
}

/// The open strip as `ui.inspect` lists a dialog, `{id, parent, key, fields: {level}}`; `None` when no strip shows.
pub fn inspected(app: &VectorcraftApp) -> Option<Value> {
    let strip = app.open_dialogs().strip.as_ref().filter(|strip| strip.in_source(app))?;
    let kind = strip.kind;
    Some(json!({ "id": kind.id(), "parent": null, "key": kind.key(), "fields": { "level": strip.level() } }))
}

/// The level a `ui.dialog.set` on a strip of `kind` asks for: field `level`, a number from 0 to 100, as `field` and
/// `value` or as the last item of `fields`. `None` when it sets nothing.
fn requested_level(kind: StripKind, params: &Value) -> Result<Option<f64>, String> {
    let level = |field: &Value, value: &Value| {
        let field = field.as_str().ok_or("`field` is not a string")?;
        if field != "level" {
            return Err(format!("the {} slider has no field `{field}`", kind.label()));
        }
        match value.as_f64() {
            Some(level) if (0.0..=100.0).contains(&level) => Ok(level),
            _ => Err("`level` must be a number from 0 to 100".to_string()),
        }
    };
    let Some(list) = params.get("fields") else {
        return match params.get("field") {
            Some(field) => level(field, params.get("value").unwrap_or(&Value::Null)).map(Some),
            None if params.get("value").is_some() => Err("missing `field`".into()),
            None => Ok(None),
        };
    };
    if params.get("field").is_some() || params.get("value").is_some() {
        return Err("`fields` takes the place of `field` and `value`".into());
    }
    let items = list.as_array().ok_or("`fields` is not a list")?;
    if items.len() > MAX_DIALOG_FIELDS {
        return Err(format!("`fields` holds {} items; at most {MAX_DIALOG_FIELDS}", items.len()));
    }
    let mut last = None;
    for item in items {
        last = Some(level(item.get("field").unwrap_or(&Value::Null), item.get("value").unwrap_or(&Value::Null))?);
    }
    Ok(last)
}

/// `ui.dialog.set`, `ui.dialog.confirm` and `ui.dialog.cancel` (`method`) when `params.dialog` names the open strip:
/// its key or the id [`inspected`] lists, or `"top"` (or no `dialog`) while `hosted_open` is false. `None` for any
/// other dialog.
///
/// `ui.dialog.set {field: "level", value}` moves the slider and previews the level, then answers with `action`
/// (`confirm` or `cancel`) when one is given; a set it refuses leaves the slider as it was. `ui.dialog.confirm` keeps
/// the preview as one undo step, as Enter does, and `ui.dialog.cancel` puts the paths back, as Escape does.
pub fn dialog_method(app: &mut VectorcraftApp, method: &str, params: &Value, hosted_open: bool) -> Option<Result<Value, String>> {
    let kind = app.open_dialogs().strip.as_ref().filter(|strip| strip.in_source(app))?.kind;
    let ours = match params.get("dialog") {
        None | Some(Value::Null) => !hosted_open,
        Some(Value::String(named)) if named == "top" => !hosted_open,
        Some(Value::String(named)) => named == kind.key() || *named == kind.id(),
        Some(named) => named.as_u64().is_some_and(|id| id.to_string() == kind.id()),
    };
    if !ours {
        return None;
    }
    let keys: &[&str] = match method {
        "ui.dialog.set" => &["dialog", "field", "value", "fields", "action"],
        "ui.dialog.confirm" | "ui.dialog.cancel" => &["dialog"],
        _ => return None,
    };
    if let Err(e) = Params(params).only(None, keys) {
        return Some(Err(e));
    }
    let answer = match (method, params.get("action")) {
        ("ui.dialog.confirm", _) => Some(true),
        ("ui.dialog.cancel", _) => Some(false),
        (_, None | Some(Value::Null)) => None,
        (_, Some(action)) if action == "confirm" => Some(true),
        (_, Some(action)) if action == "cancel" => Some(false),
        (_, Some(_)) => return Some(Err("`action` must be confirm or cancel".into())),
    };
    let level = if method == "ui.dialog.set" {
        match requested_level(kind, params) {
            Ok(None) if answer.is_none() => return Some(Err("missing `field`".into())),
            Ok(level) => level,
            Err(e) => return Some(Err(e)),
        }
    } else {
        None
    };
    let mut strip = app.open_dialogs_mut().strip.take()?;
    if let Some(level) = level {
        let before = strip.level;
        strip.level = level;
        let params = strip.params();
        let ran = strip.preview.run(app, true, kind.label(), kind.cmd(), &params);
        // Nothing ran: the canvas already previews this level, or another edit holds the interaction.
        let shown = || {
            app.session()
                .active()
                .and_then(|doc| doc.interaction.as_ref()?.preview.as_ref())
                .is_some_and(|(cmd, showing)| cmd == kind.cmd() && showing == &params)
        };
        let error = match ran {
            Some(Err(e)) => Some(e),
            None if !shown() => Some(tl!("Finish the active edit first.").to_owned()),
            _ => None,
        };
        if let Some(e) = error {
            strip.level = before;
            app.open_dialogs_mut().strip = Some(strip);
            return Some(Err(e));
        }
    }
    app.open_dialogs_mut().strip = Some(strip);
    let set = inspected(app).unwrap_or(Value::Null);
    let Some(answer) = answer else { return Some(Ok(set)) };
    let strip = app.open_dialogs_mut().strip.take()?;
    let result = if answer {
        let params = strip.params();
        strip.preview.commit(app, kind.cmd(), params).map(|_| Value::Null)
    } else {
        strip.cancel(app);
        Ok(Value::Null)
    };
    // A set with an `action` replies `{dialog, result}`: the slider as the set left it, and the answer's result.
    Some(match (method, result) {
        ("ui.dialog.set", Ok(result)) => Ok(json!({ "dialog": set, "result": result })),
        (_, result) => result,
    })
}

/// Where the strip hangs before any user drag: a point under the lowest corner on screen of the
/// selection's bounds from before the preview, centred on them, kept on the canvas.
fn base_anchor_point(view: &CanvasView, bounds: Option<Rect>) -> Pos2 {
    let canvas = view.rect;
    let at = match bounds {
        Some(b) => {
            let lowest = view.quad(b).iter().map(|c| c.y).fold(f32::NEG_INFINITY, f32::max);
            Pos2::new(view.to_screen(b.center()).x, lowest)
        }
        None => canvas.center(),
    };
    Pos2::new(at.x.clamp(canvas.left(), canvas.right()), at.y.clamp(canvas.top(), canvas.bottom()))
}

/// Where the strip hangs after applying `drag_offset`, clamped to the canvas.
fn anchor_rect(view: &CanvasView, bounds: Option<Rect>, drag_offset: egui::Vec2) -> ScreenRect {
    let canvas = view.rect;
    let at = base_anchor_point(view, bounds) + drag_offset;
    let at = Pos2::new(at.x.clamp(canvas.left(), canvas.right()), at.y.clamp(canvas.top(), canvas.bottom()));
    ScreenRect::from_min_max(at, at)
}

/// Draws the small vertical grip bar at the start of the Smooth strip and returns any pointer drag
/// delta so the user can reposition the floating slider anywhere on the canvas.
fn move_grip(ui: &mut egui::Ui) -> egui::Vec2 {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(10.0, 22.0), egui::Sense::drag());
    let dragged = resp.dragged();
    let resp = resp.on_hover_cursor(if dragged { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tl!("Move")));
    if ui.is_rect_visible(rect) {
        let active = resp.hovered() || dragged;
        let color = if active { ui.visuals().text_color() } else { ui.visuals().widgets.noninteractive.fg_stroke.color };
        let bar = ScreenRect::from_center_size(rect.center(), egui::vec2(3.0, 14.0));
        ui.painter().rect_filled(bar, 1.5, color);
    }
    let delta = if dragged { resp.drag_delta() } else { egui::Vec2::ZERO };
    if !dragged {
        resp.on_hover_text(tl!("Move"));
    }
    delta
}

/// Shows the open strip as a popover on the canvas and runs its preview; called once per frame by
/// the canvas body.
pub fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, view: &CanvasView) {
    let Some(mut strip) = app.open_dialogs_mut().strip.take() else { return };
    if !strip.in_source(app) {
        return;
    }
    let kind = strip.kind;
    let anchor = anchor_rect(view, strip.bounds, strip.drag_offset);
    let (mut level, mut open) = (strip.level, strip.open);
    let (mut auto_clicked, mut more_clicked, mut close_clicked) = (false, false, false);
    let mut drag_delta = egui::Vec2::ZERO;
    let shown = Popover::new(tl!(kind.label()), Bind::bound(&mut open))
        .overlay(|o| o.place(Place::anchored(Anchor::Rect(anchor), Side::Below, Align::Center)))
        .dismiss(Dismiss::new().outside(Outside::Absorb))
        // The keyboard opens on the slider: arrows move it, Enter keeps the result.
        .initial_focus(Initial::Default)
        .close_on_enter(true)
        .escape(true)
        .show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                if kind == StripKind::Smooth {
                    drag_delta = move_grip(ui);
                }
                auto_clicked = IconButton::new(IconSpec::svg(IconId::new("wand-sparkles"))).label(tl!(kind.auto_tip())).show(ui).clicked();
                if kind == StripKind::Smooth {
                    Icon::new(IconSpec::svg(IconId::new("dc-wrinkle"))).tooltip(tl!("Minimum Smoothing")).show(ui);
                }
                Slider::new(Bind::bound(&mut level), 0.0..=100.0).step(1.0).label(tl!(kind.label())).default_stop().show(ui);
                if kind == StripKind::Smooth {
                    Icon::new(IconSpec::svg(IconId::new("dc-arc"))).tooltip(tl!("Maximum Smoothing")).show(ui);
                    Text::new(format!("{}%", level.round().clamp(0.0, 100.0) as i32)).sample("100%").shade(Shade::Muted).show(ui);
                    close_clicked = IconButton::new(IconSpec::svg(IconId::new("x"))).label(tl!("Close")).show(ui).clicked();
                }
                if kind.has_more_options() {
                    more_clicked = IconButton::new(IconSpec::svg(IconId::new("ellipsis"))).label(tl!("More Options")).show(ui).clicked();
                }
            });
        });
    strip.level = level;
    strip.open = open;
    if drag_delta != egui::Vec2::ZERO {
        let base = base_anchor_point(view, strip.bounds);
        let canvas = view.rect;
        let next = base + strip.drag_offset + drag_delta;
        let clamped = Pos2::new(next.x.clamp(canvas.left(), canvas.right()), next.y.clamp(canvas.top(), canvas.bottom()));
        strip.drag_offset = clamped - base;
    }
    let result = match shown.output.closed {
        Some(CloseReason::Escape) => {
            strip.cancel(app);
            return;
        }
        Some(_) => {
            let params = strip.params();
            let result = strip.preview.commit(app, kind.cmd(), params).map(|_| ());
            if let Err(e) = result {
                app.status(e);
            }
            return;
        }
        None if close_clicked => {
            let params = strip.params();
            let result = strip.preview.commit(app, kind.cmd(), params).map(|_| ());
            if let Err(e) = result {
                app.status(e);
            }
            return;
        }
        None if more_clicked => {
            app.open_dialogs_mut().strip = Some(strip);
            more_options(app)
        }
        None if auto_clicked => {
            app.open_dialogs_mut().strip = Some(strip);
            auto_of(app, kind)
        }
        None => {
            let params = strip.params();
            let is_auto = params.get("auto").and_then(Value::as_bool) == Some(true);
            let answer = strip.preview.run(app, true, kind.label(), kind.cmd(), &params);
            if !is_auto {
                strip.auto = None;
            } else if let Some(Ok(v)) = &answer
                && let Some(level) = v["level"].as_f64()
            {
                strip.level = level;
                strip.auto = Some(strip.level());
            }
            app.open_dialogs_mut().strip = Some(strip);
            answer.unwrap_or(Ok(Value::Null))
        }
    };
    if let Err(e) = result {
        app.status(e);
    }
}
