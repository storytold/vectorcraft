//! Transform dialogs: Move, Rotate, Scale, Reflect and Shear (with Transform Objects, Transform
//! Patterns, Copy and Preview; Scale also has Uniform, Scale Corners and Scale Strokes & Effects;
//! Reflect's axis is Horizontal, Vertical or an angle). With Preview on, the transform shows on the
//! canvas as the values change.
//!
//! Move opens on the offset moved last, by a drag or by itself, and with the Copy and Transform
//! Objects boxes it was last confirmed with, so Enter, Enter repeats a move or a copy at the same
//! spacing.
//!
//! Rotate also has Angle Ticks While Rotating and Angle Tick Step, which are preferences: OK saves them outside the
//! rotation's undo step. With nothing to rotate the dialog opens for them alone, with its other rows dimmed.

use std::sync::Arc;

use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogId; // PLAN: assumed path of `DialogId` in the craft_ui facade
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::memory::SaveKey;
use egui::Response;
use serde_json::{Map, Value, json};

use super::form::{fields_of, grid_params, paired};
use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use super::rotation_guides::RotationGuides;
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::panels::transform::on_canvas;

/// Rotate's direction lock: the field the direction row keeps, and the two locked values. Empty is unlocked, so
/// the signed angle applies as entered; a lock applies its sign to the angle's magnitude.
const DIRECTION: &str = "direction";
const CLOCKWISE: &str = "clockwise";
const COUNTERCLOCKWISE: &str = "counterclockwise";

/// The direction lock `f` holds, when it is one of the two locked values.
fn direction_lock(f: &DialogFields) -> Option<&'static str> {
    match f.text(DIRECTION) {
        Some(CLOCKWISE) => Some(CLOCKWISE),
        Some(COUNTERCLOCKWISE) => Some(COUNTERCLOCKWISE),
        _ => None,
    }
}

/// `angle` as a locked direction turns it: the lock's sign on the magnitude, so a negative entry under a
/// counterclockwise lock still turns counterclockwise. Unlocked, the signed angle as entered; zero stays zero.
fn locked_angle(angle: f64, lock: Option<&str>) -> f64 {
    if angle == 0.0 {
        return 0.0;
    }
    match lock {
        Some(CLOCKWISE) => -angle.abs(),
        Some(COUNTERCLOCKWISE) => angle.abs(),
        _ => angle,
    }
}

/// Accepts a direction set from outside the row: empty, or one of the two locked values.
fn set_direction(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    let id = value.as_str().filter(|id| *id == "" || *id == CLOCKWISE || *id == COUNTERCLOCKWISE);
    fields.set(key, FieldValue::Text(id.ok_or_else(|| format!("`{key}`: it takes `clockwise`, `counterclockwise` or empty"))?.to_owned()));
    Ok(())
}

/// The Rotate direction row: a Clockwise and a Counterclockwise button beside the Angle, with a visible text cue
/// beside them. Unlocked, the cue names the way the entered angle turns (and zero says no direction), without
/// pressing either button; selecting one locks that direction, and selecting the locked one again unlocks it, so
/// the lock is exclusive and the typed magnitude is never changed by it. The cue is text, not colour alone, and
/// the locked button's pressed state stays the lock's only signal.
fn direction_row() -> Param {
    Param::custom(DIRECTION, tl!("Direction"), move |ui, fields, _cx: &mut CustomContext| {
        let lock = direction_lock(fields);
        let angle = fields.number("angle").unwrap_or(0.0);
        let indicated = if angle > 0.0 {
            Some(COUNTERCLOCKWISE)
        } else if angle < 0.0 {
            Some(CLOCKWISE)
        } else {
            None
        };
        let cue = match lock {
            Some(CLOCKWISE) => tl!("Locked clockwise"),
            Some(COUNTERCLOCKWISE) => tl!("Locked counterclockwise"),
            _ => match indicated {
                Some(CLOCKWISE) => tl!("Clockwise"),
                Some(COUNTERCLOCKWISE) => tl!("Counterclockwise"),
                _ => tl!("No direction"),
            },
        };
        let mut clicked: Option<&'static str> = None;
        let mut response = None;
        Row::new().show(ui, |ui, _| {
            for (id, label) in [(CLOCKWISE, tl!("Clockwise")), (COUNTERCLOCKWISE, tl!("Counterclockwise"))] {
                let tip = if lock == Some(id) {
                    tl!("Locked: every angle rotates this way. Select again to unlock.")
                } else if lock.is_none() && indicated == Some(id) {
                    tl!("The angle rotates this way. Select to lock this direction.")
                } else {
                    tl!("Select to lock this direction for every angle.")
                };
                let out = Button::new(label).id_salt(id).selected(lock == Some(id)).tooltip(tip).show(ui);
                if out.clicked() {
                    clicked = Some(id);
                }
                response = Some(out.response.clone());
            }
            ui.label(cue);
        });
        if let Some(id) = clicked {
            fields.set(DIRECTION, FieldValue::Text(if lock == Some(id) { String::new() } else { id.to_owned() }));
        }
        response.unwrap_or_else(|| ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover()))
    })
    .opens_with(FieldValue::Text(String::new()))
    .companions(["angle"])
    .on_set(set_direction)
    .not_remembered()
}

/// Where Move keeps its Copy and Transform Objects boxes between runs.
const MOVE_KEY: SaveKey = SaveKey::new("vectorcraft.move");

/// The Distance and Angle Move's last link pass saw: a change in them since, with Horizontal and
/// Vertical unchanged, means the polar pair was edited. Hidden fields (`__` keys never leave the dialog).
// PLAN: the `__polar` list is kept as two numbers; the bundle gives no `FieldValue` list reader
const POLAR_DISTANCE: &str = "__polarDistance";
const POLAR_ANGLE: &str = "__polarAngle";

/// The five transform dialogs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Object › Transform › Move.
    Move,
    /// Object › Transform › Rotate and the Rotate tool.
    Rotate,
    /// Object › Transform › Scale and the Scale tool.
    Scale,
    /// Object › Transform › Reflect and the Reflect tool.
    Reflect,
    /// Object › Transform › Shear and the Shear tool.
    Shear,
}

impl Kind {
    /// The dialog a menu command opens.
    pub fn of_command(id: &str) -> Option<Kind> {
        Some(match id {
            "object.move" => Kind::Move,
            "object.rotate" => Kind::Rotate,
            "object.scale" => Kind::Scale,
            "object.reflect" => Kind::Reflect,
            "object.shear" => Kind::Shear,
            _ => return None,
        })
    }

    /// The dialog a tool's double click or Enter opens; Move has no tool of its own.
    pub fn of_tool(kind: &str) -> Option<Kind> {
        Some(match kind {
            "rotate" => Kind::Rotate,
            "scale" => Kind::Scale,
            "reflect" => Kind::Reflect,
            "shear" => Kind::Shear,
            _ => return None,
        })
    }

    /// The command OK runs, which is also the dialog's key.
    pub(crate) fn command(self) -> &'static str {
        match self {
            Kind::Move => "object.move",
            Kind::Rotate => "object.rotate",
            Kind::Scale => "object.scale",
            Kind::Reflect => "object.reflect",
            Kind::Shear => "object.shear",
        }
    }

    /// The kind name `grid_params` keys its rows by.
    pub(crate) fn dialog_kind(self) -> &'static str {
        match self {
            Kind::Move => "move",
            Kind::Rotate => "rotate",
            Kind::Scale => "scale",
            Kind::Reflect => "reflect",
            Kind::Shear => "shear",
        }
    }

    /// The dialog's title, and the name of its preview's undo step.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Kind::Move => tl!("Move"),
            Kind::Rotate => tl!("Rotate"),
            Kind::Scale => tl!("Scale"),
            Kind::Reflect => tl!("Reflect"),
            Kind::Shear => tl!("Shear"),
        }
    }
}

/// The open transform dialog: which one, the reference point the tool click chose (none from a menu),
/// and its live preview.
pub struct Open {
    /// The dialog's id on the window's host.
    pub id: DialogId,
    /// The drawing whose selection and reference point the dialog acts on: its uid and revert count.
    document: Option<(u64, u64)>,
    /// Which transform it is.
    pub kind: Kind,
    /// The reference point of a tool click, sent with every command but Move's.
    pub origin: Option<Value>,
    /// Rotate's rows for the angle ticks, which OK saves as preferences.
    guides: Option<RotationGuides>,
    /// Nothing could turn when Rotate opened: the transform's rows are dimmed and OK saves the preferences alone.
    idle: bool,
    /// The preview on the canvas.
    pub preview: LivePreview,
    /// Names this opening to its Cancel hook, so a dialog it replaced does not cancel it.
    token: Arc<()>,
}

impl Open {
    fn in_source(&self, app: &VectorcraftApp) -> bool {
        self.document == app.session().active().map(|doc| (doc.uid, doc.reverts))
    }

    /// Whether the active drawing is the opening one, reverted since the dialog opened.
    fn reverted(&self, app: &VectorcraftApp) -> bool {
        self.document.is_some_and(|(uid, reverts)| app.session().active().is_some_and(|doc| doc.uid == uid && doc.reverts != reverts))
    }

    fn owns_preview(&self, app: &VectorcraftApp) -> bool {
        app.session().active().and_then(|doc| doc.interaction.as_ref()).is_some_and(|interaction| {
            interaction.preview.as_ref().map_or_else(|| interaction.label == self.kind.title(), |(command, _)| command == self.kind.command())
        })
    }

    fn cancel_preview(&mut self, app: &mut VectorcraftApp) {
        let preview = std::mem::take(&mut self.preview);
        if self.in_source(app) && self.owns_preview(app) {
            preview.cancel(app);
        }
    }

    /// Whether OK with `fields` turns nothing: Rotate opened with nothing to turn, or at 0° and without a copy.
    fn turns_nothing(&self, fields: &DialogFields) -> bool {
        self.idle || (self.kind == Kind::Rotate && fields.number("angle").unwrap_or(0.0) == 0.0 && !fields.bool("copy").unwrap_or(false))
    }

    /// Saves the preferences that Rotate's rows for the angle ticks changed.
    fn save_guides(&self, app: &mut VectorcraftApp, fields: &DialogFields) -> Result<(), String> {
        self.guides.map_or(Ok(()), |guides| app.prefs_dialog_save(guides.changed(fields)))
    }
}

/// Opens the dialog of `kind`; `tool` is the tool click's params (its `origin`), or `{}` from a menu.
pub fn open(app: &mut VectorcraftApp, kind: Kind, tool: &Value) {
    open_with_origin(app, kind, |_| tool.get("origin").cloned());
}

/// Opens a transform dialog whose origin is measured after restoring any preview it replaces.
pub fn open_with_origin(app: &mut VectorcraftApp, kind: Kind, origin: impl FnOnce(&mut VectorcraftApp) -> Option<Value>) {
    let Some(ctx) = app.ui_ctx() else {
        app.status("no window".to_string());
        return;
    };
    let Value::Object(opening) = opening(app, kind) else { return };
    let document = app.session().active().map(|doc| (doc.uid, doc.reverts));
    let idle = kind == Kind::Rotate && vectorcraft_engine::find_command(kind.command()).is_some_and(|c| (c.enabled)(app.session()).is_err());
    let guides = (kind == Kind::Rotate).then(|| RotationGuides::of(&app.session().prefs));
    let mut rows = rows(app, kind, &opening);
    let mut fields = fields_of(&rows, &opening);
    if idle {
        rows = rows.into_iter().map(Param::disabled).collect();
    }
    if let Some(guides) = guides {
        rows.push(Param::separator("rotationGuides"));
        rows.extend(guides.rows(app.smart_guides_on()));
        guides.fill(&mut fields);
    }
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::new(&ctx, kind.command(), fields, move |f| {
        if kind == Kind::Move {
            link_distance_and_angle(f);
        }
        let dialog = ParamDialog::new(kind.command(), kind.title(), rows.clone()).previews(!idle).values(Bind::bound(f));
        let dialog = match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        };
        if kind == Kind::Move { dialog.remember(MOVE_KEY) } else { dialog }
    });
    // A dialog this one replaces leaves its preview behind otherwise.
    let replaced = app.object_dialogs_transform_mut().take().map(|mut old| {
        old.cancel_preview(app);
        old.id
    });
    let origin = origin(app);
    let ok_ctx = ctx.clone();
    let token = Arc::new(());
    let cancel_token = Arc::clone(&token);
    let options = HeldOptions { parent: None, cancel: Some(Box::new(move |app| cancel_preview(app, &cancel_token))) };
    let Some(id) = open_held_with(app, dialog, move |app, result| ok(app, kind, &ok_ctx, result), options) else {
        app.status("no window".to_string());
        return;
    };
    // A replaced dialog of another kind closes too; a reopened one of the same kind was replaced in place.
    if let Some(old) = replaced.filter(|old| *old != id)
        && let Some(dialogs) = app.dialogs()
    {
        dialogs.with(|h| h.cancel_by_id(&ctx, old));
    }
    *app.object_dialogs_transform_mut() = Some(Open { id, document, kind, origin, guides, idle, preview: LivePreview::default(), token });
}

/// Rolls the preview back and drops the record of the opening `token` names: Cancel, Esc and the close box.
fn cancel_preview(app: &mut VectorcraftApp, token: &Arc<()>) {
    if let Some(mut open) = app.object_dialogs_transform_mut().take_if(|open| Arc::ptr_eq(&open.token, token)) {
        open.cancel_preview(app);
    }
}

/// Runs the preview of the open dialog from its current values; OK and Cancel end it.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(record) = app.object_dialogs_transform().as_ref() else { return };
    if record.idle {
        return;
    }
    let (id, kind) = (record.id, record.kind);
    let Some(dialogs) = app.dialogs() else { return };
    let shown = dialogs.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).map(|d| (d.is_previewing(), d.fields().clone())));
    let Some((on, fields)) = shown else { return };
    let Some(mut open) = app.object_dialogs_transform_mut().take() else { return };
    if !open.in_source(app) {
        open.preview = LivePreview::default();
        *app.object_dialogs_transform_mut() = Some(open);
        return;
    }
    if !open.owns_preview(app) {
        open.preview = LivePreview::default();
    }
    let (cmd, mut params) = command(app, kind, &fields, open.origin.as_ref());
    if kind == Kind::Scale {
        add_scale_options(app, &fields, &mut params);
    }
    // `run` reports a refusal on the status line itself.
    open.preview.run(app, on, kind.title(), cmd, &params);
    *app.object_dialogs_transform_mut() = Some(open);
}

/// OK: the preview is rolled back and the command run as without one, so its undo step, its journal
/// entry and Transform Again are the same either way.
fn ok(app: &mut VectorcraftApp, kind: Kind, ctx: &egui::Context, result: &ParamResult) -> Result<(), String> {
    let Some(mut open) = app.object_dialogs_transform_mut().take() else { return Err("the Transform dialog is closed".into()) };
    if open.id != result.id || open.kind != kind {
        *app.object_dialogs_transform_mut() = Some(open);
        return Err("the Transform dialog was replaced".into());
    }
    // The preferences are no part of a rotation, so they are saved whichever drawing is active, with no undo step.
    if open.turns_nothing(&result.fields) {
        open.cancel_preview(app);
        let saved = open.save_guides(app, &result.fields);
        if saved.is_err() {
            *app.object_dialogs_transform_mut() = Some(open);
        }
        return saved;
    }
    if !open.in_source(app) {
        let why = if open.reverted(app) {
            tl!("The document was reverted. Reopen this dialog to continue.")
        } else {
            tl!("Return to the original drawing to apply the transform")
        };
        *app.object_dialogs_transform_mut() = Some(open);
        return Err(why.into());
    }
    open.cancel_preview(app);
    // Keep typing first, then refuse OK while another edit remains active, as `LivePreview::commit`
    // does; the command would otherwise run inside that edit.
    let finished = if app.session().in_interaction() { app.keep_typing() } else { Ok(()) };
    if let Err(error) = finished {
        *app.object_dialogs_transform_mut() = Some(open);
        return Err(error);
    }
    if app.session().in_interaction() {
        *app.object_dialogs_transform_mut() = Some(open);
        return Err(tl!("Finish the active edit first.").into());
    }
    let fields = &result.fields;
    let (cmd, mut params) = command(app, kind, fields, open.origin.as_ref());
    *app.object_dialogs_transform_mut() = Some(open);
    if kind == Kind::Scale {
        params = with_scale_options(app, fields, params)?;
    }
    if let Err(e) = app.run(cmd, params) {
        if e.contains(vectorcraft_engine::OFF_DRAWING_AREA_ERR) {
            super::confirm::tell_over(app, result.id, &e, "");
        }
        return Err(e);
    }
    if kind == Kind::Move {
        // Move's Transform Patterns stays as confirmed: it is the preference it starts from.
        let patterns = transform_patterns(app, fields);
        if patterns != app.session().prefs.transform_pattern_tiles {
            app.run("prefs.set", json!({"key": "transformPatternTiles", "value": patterns}))?;
        }
    }
    result.remember(ctx);
    // The art has turned, so a preference that cannot be saved is reported and does not hold the dialog open.
    if let Some(open) = app.object_dialogs_transform_mut().take()
        && let Err(error) = open.save_guides(app, fields)
    {
        app.status(error);
    }
    Ok(())
}

/// The fields `kind` opens with: the last offset for Move, the reference values of the others, and the
/// option boxes from the preferences.
fn opening(app: &VectorcraftApp, kind: Kind) -> Value {
    let prefs = &app.session().prefs;
    let mut fields = match kind {
        Kind::Move => {
            let [dx, dy, distance, angle] = offset(last_move(app).map_or([0.0; 2], |(dx, dy)| [dx, dy]));
            json!({"dx": dx, "dy": dy, "distance": distance, "angle": angle, POLAR_DISTANCE: distance, POLAR_ANGLE: angle})
        }
        Kind::Rotate => json!({"angle": 0}),
        Kind::Scale => json!({"sx": 100, "sy": 100, "uniform": true, "corners": prefs.scale_corners, "strokes": prefs.scale_strokes}),
        Kind::Reflect => json!({"axis": "vertical", "angle": 90}),
        Kind::Shear => json!({"angle": 0, "axis": "horizontal", "axisAngle": 0}),
    };
    fields["objects"] = json!(true);
    fields["patterns"] = json!(prefs.transform_pattern_tiles);
    fields
}

/// The dialog's rows: the grid of `kind`, then its check boxes. Move's number rows and Transform
/// Patterns are decided by the journal and the preference, not by what the dialog remembers.
fn rows(app: &VectorcraftApp, kind: Kind, opening: &Map<String, Value>) -> Vec<Param> {
    let mut rows = grid_params(kind.dialog_kind(), opening, general_lengths(app));
    if kind == Kind::Rotate {
        // The direction row is the custom one below; drop any generated row of the same key so it is not drawn twice.
        rows.retain(|row| row.key != DIRECTION);
        let after_angle = rows.iter().position(|row| row.key == "angle").map_or(0, |at| at + 1);
        rows.insert(after_angle, direction_row());
    }
    if kind == Kind::Move {
        rows = rows.into_iter().map(Param::not_remembered).collect();
    }
    let mut checks: Vec<(&str, &str)> = Vec::new();
    if kind == Kind::Scale {
        checks.push(("uniform", tl!("Uniform")));
        checks.extend(SCALE_OPTIONS.map(|(field, _, label)| (field, tl!(label))));
    }
    checks.extend([("objects", tl!("Transform Objects")), ("patterns", tl!("Transform Patterns")), ("copy", tl!("Copy (make a transformed copy)"))]);
    rows.extend(checks.into_iter().map(|(key, label)| {
        let default = opening.get(key).and_then(Value::as_bool).unwrap_or(false);
        let row = Param::new(key, label, ParamKind::bool(default));
        if key == "patterns" { row.not_remembered() } else { row }
    }));
    paired(rows, &[("corners", "strokes"), ("objects", "patterns")])
}

/// `[dx, dy, distance, angle]` of the offset `(dx, dy)`. The angle is counter-clockwise on the page and
/// y points down, so 90° moves up.
fn offset([dx, dy]: [f64; 2]) -> [f64; 4] {
    [dx, dy, dx.hypot(dy), (-dy).atan2(dx).to_degrees()].map(clean)
}

/// Move's Distance and Angle (fields `distance`, `angle`) and Horizontal and Vertical (`dx`, `dy`)
/// are the same offset: the pair edited since the last call (the hidden polar fields hold the values
/// then) sets the other.
fn link_distance_and_angle(f: &mut DialogFields) {
    let [dx, dy, distance, angle] = ["dx", "dy", "distance", "angle"].map(|k| f.number(k).unwrap_or(0.0));
    let polar_edited = match (f.number(POLAR_DISTANCE), f.number(POLAR_ANGLE)) {
        (Some(d), Some(a)) => (d, a) != (distance, angle),
        _ => false,
    };
    let [dx, dy, distance, angle] = if polar_edited {
        let a = angle.to_radians();
        // An angle past 180° reads as its negative one (270° is -90°), as the documented dialog has it.
        let turn = angle.rem_euclid(360.0);
        let angle = if turn > 180.0 { turn - 360.0 } else { turn };
        [distance * a.cos(), -distance * a.sin(), distance, angle].map(clean)
    } else {
        offset([dx, dy])
    };
    for (k, v) in [("dx", dx), ("dy", dy), ("distance", distance), ("angle", angle), (POLAR_DISTANCE, distance), (POLAR_ANGLE, angle)] {
        f.set(k, v);
    }
}

/// `v` without the float noise of the trigonometry (cos 90° is not quite 0). Adding 0 turns -0
/// into 0.
fn clean(v: f64) -> f64 {
    (v * 1e6).round() / 1e6 + 0.0
}

/// The offset of the last move the session's journal keeps: a drag that moved the selection (a
/// Transform that only translates) or Move.
fn last_move(app: &VectorcraftApp) -> Option<(f64, f64)> {
    let length = |v: Option<&Value>| match v {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => vectorcraft_doc::Unit::Points.parse(s),
        _ => Some(0.0),
    };
    let finite = |(dx, dy): (f64, f64)| (dx.is_finite() && dy.is_finite()).then_some((dx, dy));
    app.session().journal.iter().rev().find_map(|(id, p)| match id.as_str() {
        "object.move" => finite((length(p.get("dx"))?, length(p.get("dy"))?)),
        "object.transform" => {
            let [a, b, c, d, e, f] = vectorcraft_engine::cmd::matrix_param(p, "matrix")?.as_coeffs();
            let translates = (a, b, c, d) == (1.0, 0.0, 0.0, 1.0) && (e, f) != (0.0, 0.0);
            translates.then_some((e, f)).and_then(finite)
        }
        _ => None,
    })
}

/// Transform Patterns: the dialog's field, else General › Transform Pattern Tiles.
pub(crate) fn transform_patterns(app: &VectorcraftApp, f: &DialogFields) -> bool {
    f.bool("patterns").unwrap_or(app.session().prefs.transform_pattern_tiles)
}

/// Transform Objects: the dialog's field, on until it is switched off (the pattern tiles alone
/// transform then, with Transform Patterns).
pub(crate) fn transform_objects(f: &DialogFields) -> bool {
    f.bool("objects").unwrap_or(true)
}

/// Add the dialog's Transform Objects and Transform Patterns options to command `params`.
pub(crate) fn add_object_options(app: &VectorcraftApp, f: &DialogFields, params: &mut Value) {
    params["objects"] = json!(transform_objects(f));
    params["patterns"] = json!(transform_patterns(app, f));
}

/// The scale options: (dialog field, preference, label).
const SCALE_OPTIONS: [(&str, &str, &str); 2] = [("corners", "scaleCorners", "Scale Corners"), ("strokes", "scaleStrokes", "Scale Strokes & Effects")];

/// A scale option's value: the dialog's field, else the preference.
pub(crate) fn scale_option(app: &VectorcraftApp, f: &DialogFields, field: &str) -> bool {
    let prefs = &app.session().prefs;
    f.bool(field).unwrap_or(if field == "corners" { prefs.scale_corners } else { prefs.scale_strokes })
}

/// Add the dialog's scale options to command `params`.
pub(crate) fn add_scale_options(app: &VectorcraftApp, f: &DialogFields, params: &mut Value) {
    for (field, _, _) in SCALE_OPTIONS {
        params[field] = json!(scale_option(app, f, field));
    }
}

/// `params` with the dialog's scale options, which also become the preferences (they are shared
/// with the Transform panel and Preferences, as in the reference app).
pub(crate) fn with_scale_options(app: &mut VectorcraftApp, f: &DialogFields, mut params: Value) -> Result<Value, String> {
    add_scale_options(app, f, &mut params);
    let prefs: Map<String, Value> = SCALE_OPTIONS.iter().map(|(field, pref, _)| (pref.to_string(), params[*field].clone())).collect();
    app.run("prefs.set", json!({ "values": prefs }))?;
    Ok(params)
}

/// Pass a tool-chosen reference point through to transform commands.
fn origin_params(origin: Option<&Value>, mut p: Value) -> Value {
    if let Some(o) = origin {
        p["origin"] = o.clone();
    }
    p
}

/// The dialog's command and its params (Scale's without its scale options).
fn command(app: &VectorcraftApp, kind: Kind, f: &DialogFields, origin: Option<&Value>) -> (&'static str, Value) {
    let number = |key: &str, default: f64| f.number(key).unwrap_or(default);
    let axis = f.text("axis").unwrap_or("");
    let mut params = match kind {
        Kind::Move => json!({"dx": number("dx", 0.0), "dy": number("dy", 0.0)}),
        Kind::Rotate => json!({"angle": locked_angle(number("angle", 0.0), direction_lock(f))}),
        Kind::Scale => {
            let sx = number("sx", 100.0);
            let sy = if f.bool("uniform").unwrap_or(false) { sx } else { number("sy", 100.0) };
            json!({"sx": sx, "sy": sy})
        }
        // The axis by name, or the angle it is at.
        Kind::Reflect if axis == "angle" => json!({"axis": number("angle", 90.0)}),
        Kind::Reflect => json!({"axis": if axis.is_empty() { "vertical" } else { axis }}),
        Kind::Shear if axis == "angle" => json!({"angle": number("angle", 0.0), "axis": number("axisAngle", 0.0)}),
        Kind::Shear => json!({"angle": number("angle", 0.0), "axis": axis}),
    };
    params["copy"] = json!(f.bool("copy").unwrap_or(false));
    add_object_options(app, f, &mut params);
    // Scale and Reflect act about the center of the bounds square to the page already, and the box of
    // direct-selected anchors is always square to the page. A copy is of the whole objects, and with
    // Transform Objects off the pattern tiles of the whole objects transform.
    let whole = params["copy"] == true || params["objects"] == false || app.session().active().is_some_and(|st| st.selection.anchors.is_empty());
    if origin.is_none() && whole && matches!(kind, Kind::Rotate | Kind::Shear) && app.session().prefs.bounding_box_stays_square {
        params["pivot"] = json!("page");
    }
    // Move has no reference point.
    let params = if kind == Kind::Move { params } else { origin_params(origin, params) };
    (kind.command(), on_canvas(app, params))
}
