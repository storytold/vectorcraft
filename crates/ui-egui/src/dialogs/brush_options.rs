//! Brush Options (double-click a brush in the Brushes panel, or the panel menu's Brush Options…).
//! Calligraphic Brush Options: Name, then Angle, Roundness and Size, each Fixed, Random, Pressure,
//! Tilt, Bearing or Rotation with its Variation, over live previews of the nib and of a stroke
//! (light, heavy, light pressure). Bristle Brush Options: Name (a new bristle brush name that is too
//! long is refused at OK), Shape and the bristle sliders. Scatter, Art and Pattern Brush Options: see
//! [`super::brush_art_options`]. A changed OK runs `brush.options` (strokes painted with the brush update);
//! accepting unchanged settings closes without an Undo step.
//! A name another brush has, or a new bristle brush name that is too long, keeps the dialog open.
//!
//! Fields: `__brush` (the brush's name), `__type` (`calligraphic` | `bristle` | `scatter` | `art` |
//! `pattern`), `name`.
//! Calligraphic: `angle` (−180..180°), `roundness` (0..100 %), `size` (0..1296 pt), and per value
//! `angleMode`, `roundnessMode`, `sizeMode` (`fixed` | `random` | `pressure` | `tilt` | `bearing` |
//! `rotation`) and
//! `angleVariation`, `roundnessVariation`, `sizeVariation`. Bristle: `shape` (`roundPoint`…),
//! `size` (pt), `length` (25..300 %), `density`, `thickness`, `opacity`, `stiffness` (1..100 %).
//!
//! New Brush opens the dialog for a brush that does not exist yet ([`open_new`]), with `__create`
//! and, for dropped art, `__ids`: OK runs `brush.new` instead, which gives a name another brush has
//! a number, and Cancel adds nothing.
//!
//! The panel menu's Options of Selected Object opens the dialog on the brush of the first selected
//! brushed path, with that path's own settings ([`open_object`]), with `__object`, `__targets` (the
//! brushed paths), `__opened` (the values it opened with) and `__doc` (the uid of the document). It
//! has no name, and of the Art and Pattern brush options only those a path can set for itself. OK
//! runs `brush.objectOptions` with the values changed since it opened: the paths change and the
//! brush stays as it is. OK after another document has become the active one changes nothing.

use std::sync::{Arc, Mutex, PoisonError};

use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing, WrapWidth};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::{Picture, PictureSize};
use craft::ui::form::{Field, FieldDecimals, SliderField, SliderFieldLayout};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::pickers::Select;
use craft::ui::primitives::{ContentPainterCx, StrokeWidth};
use craft::ui::runtime::env::{Env, Label, UnitKind};
use craft::ui::text::NumberField;
use egui::{Color32, Rect, Stroke, Ui, pos2, vec2};
use serde_json::{Map, Value, json};
use vectorcraft_brush::{Bristle, Brush, BrushKind, Calligraphic, Variation};
use vectorcraft_doc::{AppearanceItem, ClippingPathAt, ColorProfiles, Document, NodeId};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::ObjectKinds;

use super::brush_art_options::ArtSource;
use super::color_context::OwnerProfiles;
use super::set_rules::{set_choice, set_number_in};
use super::{brush_art_options, form, host};
use crate::VectorcraftApp;

// PLAN: the `craft::ui::…` import paths above follow the framework crates' module layout; the app tree
// has no other user of these components yet. `brush_art_options::{params, edited_def, fields,
// heading, rows}` are called with `&DialogFields` where they took `&Dialog`.

/// The dialog key of Brush Options.
pub const KIND: &str = "brushOptions";

/// The field of a Brush Options dialog that New Brush opened.
const CREATE: &str = "__create";

/// The field of such a dialog holding the ids of the art dropped on the Brushes panel.
const IDS: &str = "__ids";

/// The field of a Brush Options dialog that Options of Selected Object opened.
pub(super) const OBJECT: &str = "__object";

/// The field of such a dialog holding the brushed paths it sets.
const TARGETS: &str = "__targets";

/// The field of such a dialog holding the `brush.objectOptions` params it opened with.
const OPENED: &str = "__opened";

/// The field of such a dialog holding the uid of the document it opened in.
const DOC: &str = "__doc";

/// The field of such a dialog holding the option keys a path can set for itself.
const KEYS: &str = "__keys";

/// Calligraphic values: (field, label, suffix, decimals), in [`Calligraphic::RANGES`] order.
const CALLI: [(&str, &str, &str, usize); 3] = [("angle", "Angle:", "°", 0), ("roundness", "Roundness:", "%", 0), ("size", "Size:", " pt", 1)];

/// Bristle sliders: (field, label, range), in percent.
const BRISTLE: [(&str, &str, (f64, f64)); 5] = [
    ("length", "Bristle Length:", Bristle::LENGTH_RANGE),
    ("density", "Bristle Density:", Bristle::PERCENT_RANGE),
    ("thickness", "Bristle Thickness:", Bristle::PERCENT_RANGE),
    ("opacity", "Paint Opacity:", Bristle::PERCENT_RANGE),
    ("stiffness", "Stiffness:", Bristle::PERCENT_RANGE),
];

/// Bristle tip shapes: (value, label).
const SHAPES: [(&str, &str); 10] = [
    ("roundPoint", "Round Point"),
    ("flatPoint", "Flat Point"),
    ("roundBlunt", "Round Blunt"),
    ("flatBlunt", "Flat Blunt"),
    ("roundCurve", "Round Curve"),
    ("flatCurve", "Flat Curve"),
    ("roundAngle", "Round Angle"),
    ("flatAngle", "Flat Angle"),
    ("roundFan", "Round Fan"),
    ("flatFan", "Flat Fan"),
];

/// The string in field `key`, empty when it has none.
fn string(d: &DialogFields, key: &str) -> String {
    d.text(key).unwrap_or_default().to_string()
}

/// The flag in field `key`, false when it has none.
fn flag(d: &DialogFields, key: &str) -> bool {
    d.bool(key).unwrap_or(false)
}

/// The JSON value a private marker or an edited definition is kept as in field `key`.
pub(crate) fn json<'a>(d: &'a DialogFields, key: &str) -> Option<&'a Value> {
    match d.get(key)? {
        FieldValue::Json(value) => Some(value),
        _ => None,
    }
}

/// The uid of the active document, in the form the `__doc` field keeps it.
fn active_uid(app: &VectorcraftApp) -> Option<i64> {
    app.session.active().and_then(|doc| i64::try_from(doc.uid).ok())
}

/// The title of Brush Options for brush type `ty`.
fn title(ty: &str, object: bool) -> String {
    if object {
        return tl!("Options of Selected Object").to_string();
    }
    match ty {
        "bristle" => tl!("Bristle Brush Options").to_string(),
        "calligraphic" => tl!("Calligraphic Brush Options").to_string(),
        ty => brush_art_options::heading(ty).to_string(),
    }
}

/// The key of the field holding the variation mode of value `key`.
pub(super) fn mode_key(key: &str) -> String {
    format!("{key}Mode")
}

fn variation_key(key: &str) -> String {
    format!("{key}Variation")
}

/// Open the options of brush `name` (default: the selected path's brush, else the current one).
pub fn open(app: &mut VectorcraftApp, name: Option<&str>) -> Result<Value, String> {
    let name = match name {
        Some(n) => n.to_string(),
        None => target(app).ok_or("no brush selected")?,
    };
    let def = app.run("brush.get", json!({ "name": name }))?;
    let b = Brush::from_value(def.clone()).map_err(|e| e.to_string())?;
    let mut f = fields(&b, def)?;
    f.insert("__brush".into(), json!(b.name));
    if let Some(st) = app.session.active() {
        f.insert("__patterns".into(), pattern_snapshot(&st.doc));
    }
    open_dialog(app, &f, None)
}

/// The document's patterns as JSON, each clipping path first among its clip's members: JSON does
/// not keep the mark of a compound path or type, so its place names it. The document keeps its
/// order.
fn pattern_snapshot(doc: &Document) -> Value {
    let mut patterns = doc.patterns.clone();
    for root in patterns.iter_mut().flat_map(|p| p.art.iter_mut()) {
        Arc::make_mut(root).put_clipping_paths(ClippingPathAt::First);
    }
    serde_json::to_value(&patterns).unwrap_or_default()
}

/// Opens the hosted dialog over the fields `f` (`__type` says which brush type's rows it has).
/// `object_keys` are the option keys of Options of Selected Object, which the dialog then records
/// with the values it opened with. OK reaches [`ok`] once the dialog's own rows accept it.
fn open_dialog(app: &mut VectorcraftApp, f: &Map<String, Value>, object_keys: Option<&[&str]>) -> Result<Value, String> {
    let source = app.session.active().ok_or("no document open")?;
    let (document, reverts) = (source.uid, source.reverts);
    let ty = f.get("__type").and_then(Value::as_str).unwrap_or_default();
    let object = object_keys.is_some();
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let profiles = OwnerProfiles::of_active(app);
    let can_use_profile = f.get("__canUseWidthProfile").and_then(Value::as_bool).unwrap_or(false);
    let size_source = f.get("sizeSource").and_then(Value::as_str).map(|source| (source, can_use_profile));
    // Modal: no edit changes the art while the dialog is open, so the previews read this snapshot. A command can still
    // assign the drawing other profiles, which they follow through `profiles`.
    let rows = rows(ty, object, size_source, &ArtSource::of(source), &profiles, crate::canvas::rulers::unit_kind(app.session.general_unit()));
    let title = Label::from(title(ty, object));
    let mut initial = form::fields_of(&rows, f);
    // The hidden values the rows read whole stay JSON: an untagged read makes an array a list of values.
    for key in ["__def", "__patterns", "__colors"] {
        if let Some(value) = f.get(key) {
            initial.set(key, FieldValue::Json(value.clone()));
        }
    }
    if let Some(keys) = object_keys {
        if let Some(source) = f.get("__openedSizeSource").and_then(Value::as_str) {
            initial.set("__openedSizeSource", source.to_string());
        }
        let opened = object_params(&initial, keys);
        initial.set(OPENED, FieldValue::Json(Value::Object(opened)));
        initial.set(KEYS, FieldValue::Json(json!(keys)));
    }
    let unchanged = (!object && !flag(&initial, CREATE)).then(|| (string(&initial, "name"), string(&initial, "__brush"), params(&initial)));
    // The canvas of the current window: the Key Color dropper samples there while the dialog is open.
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::new(&ctx, KIND, initial, move |fields| {
        let dialog = ParamDialog::new(KIND, title.clone(), rows.clone()).values(Bind::bound(fields));
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    })
    .held_ok();
    let id = host::open_held(app, dialog, move |app, result: &ParamResult| {
        match app.session.active().filter(|st| st.uid == document) {
            Some(source) if source.reverts != reverts => {
                return Err(tl!("The document was reverted. Reopen this dialog to continue.").into());
            }
            None if !object => return Err(tl!("Return to the original drawing to edit its brush").into()),
            _ => {}
        }
        if let Some((opened_name, brush, opened_params)) = &unchanged {
            let name = string(&result.fields, "name");
            // The command ignores an empty name and trims a supplied rename.
            let same_name = name == *opened_name || name.trim().is_empty() || name.trim() == brush;
            if same_name && params(&result.fields) == *opened_params {
                // A deleted brush still reports its normal error instead of accepting a stale dialog.
                return app.run("brush.get", json!({"name": brush})).map(|_| ());
            }
        }
        ok(app, result)
    })
    .ok_or("no window")?;
    app.ui.brush_options = Some(id);
    app.color_dialogs.bind(id, document, profiles);
    Ok(Value::Null)
}

/// Once a frame: runs the Key Color pick of the open Brush Options, and forgets the dialog once it
/// is gone, ending a pick it left.
pub(super) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(id) = app.ui.brush_options else { return };
    let Some(dialogs) = app.dialogs() else { return };
    let open =
        dialogs.with(|host| host.get_mut_by_id::<HostedParamDialog>(id).map(|dialog| brush_art_options::key_color_pick(app, dialog)).is_some());
    if !open {
        app.ui.brush_options = None;
        if app.ui.brush_key_color_pick.as_ref().is_some_and(|pick| pick.dialog == id) {
            brush_art_options::end_key_color_pick(app, true);
        }
    }
}

/// The fields of brush `b`, whose definition is `def`.
fn fields(b: &Brush, def: Value) -> Result<Map<String, Value>, String> {
    let mut f = Map::new();
    f.insert("name".into(), json!(b.name));
    f.insert("__type".into(), json!(b.kind.type_id()));
    match &b.kind {
        BrushKind::Calligraphic(c) => {
            let values = [c.angle, c.roundness, c.size];
            for (i, (key, ..)) in CALLI.iter().enumerate() {
                let (Some(v), Some(var), Some(mode)) = (values.get(i), c.variation.get(i), c.modes().get(i).copied()) else { continue };
                f.insert((*key).into(), json!(v));
                f.insert(variation_key(key), json!(var));
                f.insert(mode_key(key), json!(mode.id()));
            }
        }
        BrushKind::Bristle(b) => {
            let v = serde_json::to_value(b).map_err(|e| e.to_string())?;
            for key in ["shape", "size"].into_iter().chain(BRISTLE.map(|r| r.0)) {
                f.insert(key.into(), v.get(key).cloned().unwrap_or(Value::Null));
            }
        }
        // The definition goes along, for the preview (and the art it carries).
        BrushKind::Scatter(_) | BrushKind::Art(_) | BrushKind::Pattern(_) => brush_art_options::fields(b, def, &mut f),
    }
    Ok(f)
}

/// Can Brush Options open without a name (the selected path's brush, else the current one, exists)?
pub fn available(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    target(app).is_some_and(|n| vectorcraft_brush::find(&st.doc, &n).is_some())
}

/// The brush Brush Options opens on without a name: the selected path's brush, else the current one.
fn target(app: &VectorcraftApp) -> Option<String> {
    let st = app.session.active()?;
    let selected = st.selection.objects.first().and_then(|id| vectorcraft_engine::cmd::drawn_brush(&st.doc, *id));
    selected.map(str::to_string).or_else(|| vectorcraft_brush::current(&st.doc))
}

/// The brush that the first brushed stroke of path `id` paints with, in library `lib`.
fn stroke_brush<'a>(app: &VectorcraftApp, lib: &'a [Brush], id: NodeId) -> Option<&'a Brush> {
    let n = app.session.active()?.doc.node(id)?;
    n.appearance.items.iter().find_map(|i| match i {
        AppearanceItem::Stroke(st) => st.brush.as_deref().and_then(|name| lib.iter().find(|b| b.name == name)),
        AppearanceItem::Fill(_) => None,
    })
}

/// Whether the kinds of the selected objects of `st` rule out that an object that takes a brush for the selection
/// ([`vectorcraft_engine::cmd::brush_targets`]) has one on a stroke, hidden strokes included. When they do not, as for a
/// member of a compound path, the objects have to be looked at.
pub(crate) fn selects_no_brush(st: &DocState) -> bool {
    st.selects_none(ObjectKinds::HOLDS_BRUSH) && st.within_none(ObjectKinds::COMPOUND | ObjectKinds::COMPOUND_SHAPE)
}

/// Can Options of Selected Object open: does an object that `brush.objectOptions` takes for the
/// selection ([`vectorcraft_engine::cmd::brush_targets`]) paint with a brush, are all their brushes
/// of one type, and can a path set options of its own for that type?
pub fn object_available(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    let ids = &st.selection.objects;
    if ids.is_empty() || selects_no_brush(st) {
        return false;
    }
    let lib = vectorcraft_brush::library(&st.doc);
    let doc = &st.doc;
    // The brush of every brushed stroke of the objects the command sets.
    let mut brushes: Vec<&Brush> = vec![];
    for n in vectorcraft_engine::cmd::brush_targets(doc, ids).into_iter().filter_map(|id| doc.node(id)) {
        for i in &n.appearance.items {
            if let AppearanceItem::Stroke(s) = i
                && let Some(b) = s.brush.as_deref().and_then(|name| lib.iter().find(|b| b.name == name))
            {
                brushes.push(b);
            }
        }
    }
    let Some(first) = brushes.first() else { return false };
    !first.kind.stroke_option_keys().is_empty() && brushes.iter().all(|b| b.kind.type_id() == first.kind.type_id())
}

/// Open Options of Selected Object: the Brush Options of the brush the first selected brushed path
/// paints with, at that path's own settings, without the name and with only the options a path can
/// set for itself.
pub fn open_object(app: &mut VectorcraftApp) -> Result<Value, String> {
    let r = app.run("brush.objectOptions", json!({}))?;
    let targets = r["ids"].clone();
    let first = targets.get(0).and_then(Value::as_u64).map(NodeId).ok_or("no path painted with a brush is selected")?;
    let st = app.session.active().ok_or("no document open")?;
    let (lib, doc) = (vectorcraft_brush::library(&st.doc), st.uid);
    let b = stroke_brush(app, &lib, first).ok_or("no path painted with a brush is selected")?;
    let own: Map<String, Value> = serde_json::from_value(r["options"].clone()).unwrap_or_default();
    let edited = b.with_stroke_options(&own)?;
    let def = serde_json::to_value(&edited).map_err(|e| e.to_string())?;
    let mut f = fields(&edited, def)?;
    f.insert("__brush".into(), json!(b.name));
    if r["canUseWidthProfile"] == true || r["canStopUsingWidthProfile"] == true {
        f.insert("__canUseWidthProfile".into(), r["canUseWidthProfile"].clone());
        let source = if r["mixedWidthProfileSource"] == true {
            "mixed"
        } else if r["useWidthProfile"] == true {
            "profile"
        } else {
            "brush"
        };
        f.insert("sizeSource".into(), json!(source));
        f.insert("__openedSizeSource".into(), json!(source));
    }
    f.insert(OBJECT.into(), json!(true));
    f.insert(TARGETS.into(), targets);
    f.insert(DOC.into(), json!(doc));
    open_dialog(app, &f, Some(b.kind.stroke_option_keys()))
}

/// The fields' `brush.options` params that a path can set for itself (`keys`).
fn object_params(d: &DialogFields, keys: &[&str]) -> Map<String, Value> {
    match params(d) {
        Value::Object(p) => p.into_iter().filter(|(k, _)| keys.contains(&k.as_str())).collect(),
        _ => Map::new(),
    }
}

/// What of option value `now` changed from `was`, the value it opened with: `None` when nothing
/// did; of a range or a list of modes, the items that changed with `null` for the others, and of a
/// colorization, the fields that changed. The paths keep their own values for the rest.
fn changed_part(was: Option<&Value>, now: Value) -> Option<Value> {
    match (was, now) {
        (Some(w), n) if *w == n => None,
        (Some(Value::Array(w)), Value::Array(n)) if w.len() == n.len() => {
            Some(Value::Array(w.iter().zip(n).map(|(w, n)| if *w == n { Value::Null } else { n }).collect()))
        }
        (Some(Value::Object(w)), Value::Object(n)) => Some(Value::Object(n.into_iter().filter(|(f, v)| w.get(f) != Some(v)).collect())),
        (_, n) => Some(n),
    }
}

/// OK of Options of Selected Object: `brush.objectOptions` on the paths it opened for, with the
/// values changed since it opened ([`changed_part`]). When another document has become the active
/// one, it closes as Cancel does and changes nothing.
fn confirm_object(app: &mut VectorcraftApp, d: &DialogFields) -> Result<(), String> {
    if d.int(DOC) != active_uid(app) {
        return Ok(());
    }
    let keys: Vec<String> = json(d, KEYS).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let opened = json(d, OPENED).and_then(Value::as_object).cloned().unwrap_or_default();
    let changed: Map<String, Value> =
        object_params(d, &keys).into_iter().filter_map(|(k, v)| changed_part(opened.get(&k), v).map(|v| (k, v))).collect();
    let targets = json(d, TARGETS).cloned().unwrap_or_default();
    let source = string(d, "sizeSource");
    let opened_source = string(d, "__openedSizeSource");
    let mut request = json!({ "ids": targets, "params": changed });
    if !opened_source.is_empty() && source != opened_source && matches!(source.as_str(), "brush" | "profile") {
        request["useWidthProfile"] = json!(source == "profile");
    }
    app.run("brush.objectOptions", request).map(|_| ())
}

/// Open the Brush Options of a new brush of type `ty` (`calligraphic` | `scatter` | `art` |
/// `bristle` | `pattern`), the second step of New Brush. The fields start from the type's default
/// values and the name "New <Type> Brush", numbered when another brush has it. A scatter or art
/// brush takes the art `brush.selectionArt` gives for `ids` (else for the selection) as its art,
/// and a pattern brush takes it as its side tile; the preview draws it. Without that art nothing
/// opens.
pub(super) fn open_new(app: &mut VectorcraftApp, ty: &str, ids: Option<Value>) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document open")?;
    let patterns = pattern_snapshot(&st.doc);
    let title: String = ty.chars().take(1).flat_map(char::to_uppercase).chain(ty.chars().skip(1)).collect();
    let name = vectorcraft_brush::unique_name(&st.doc, &vectorcraft_brush::library(&st.doc), &format!("New {title} Brush"));
    let mut def = json!({ "name": name, "type": ty });
    let art_key = match ty {
        "scatter" | "art" => Some("art"),
        "pattern" => Some("side"),
        _ => None,
    };
    if let Some(key) = art_key {
        let mut r = app.run("brush.selectionArt", ids.clone().map_or_else(|| json!({}), |ids| json!({ "ids": ids })))?;
        let art = r["art"].take();
        if art.is_null() {
            return Err("nothing selected".into());
        }
        def[key] = art;
    }
    let mut b = Brush::from_value(def).map_err(|e| e.to_string())?;
    b.sanitize();
    let def = serde_json::to_value(&b).map_err(|e| e.to_string())?;
    let mut f = fields(&b, def)?;
    f.insert("__patterns".into(), patterns);
    f.insert(CREATE.into(), json!(true));
    if let Some(ids) = ids {
        f.insert(IDS.into(), ids);
    }
    open_dialog(app, &f, None)
}

/// OK of a new brush's Brush Options: `brush.new` with the type, the name, the values set, the art
/// the dialog opened with (`art` or `side` of `__def`, which the preview draws) and the dropped
/// art's ids. A selection changed or cleared while the dialog is open does not change the art.
fn create(app: &mut VectorcraftApp, d: &DialogFields) -> Result<(), String> {
    let mut brush_params = params(d);
    if string(d, "__type") == "pattern" {
        if string(d, "sideTile") == "none" {
            return Err("You must choose a side pattern.".into());
        }
        let preview = brush_art_options::edited_def(d);
        for key in [
            "side",
            "side_frame",
            "side_swatch",
            "outer_corner",
            "outer_corner_frame",
            "outer_corner_swatch",
            "outer_source",
            "inner_corner",
            "inner_corner_frame",
            "inner_corner_swatch",
            "inner_source",
            "start",
            "start_frame",
            "start_swatch",
            "end",
            "end_frame",
            "end_swatch",
        ] {
            if let Some(value) = preview.get(key) {
                brush_params[key] = value.clone();
            }
        }
    }
    if let Some(def) = json(d, "__def") {
        for key in ["art", "side"] {
            if let Some(art) = def.get(key).filter(|v| !v.is_null() && brush_params.get(key).is_none_or(Value::is_null)) {
                brush_params[key] = art.clone();
            }
        }
    }
    let mut p = json!({ "type": string(d, "__type"), "name": string(d, "name").trim(), "params": brush_params });
    if let Some(ids) = json(d, IDS) {
        p["ids"] = ids.clone();
    }
    app.run("brush.new", p).map(|_| ())
}

/// OK: make the new brush when New Brush opened the dialog, else edit the brush. A refusal keeps the
/// dialog open with the reason under its rows.
fn ok(app: &mut VectorcraftApp, answer: &ParamResult) -> Result<(), String> {
    let d = &answer.fields;
    if flag(d, CREATE) {
        create(app, d)
    } else if flag(d, OBJECT) {
        confirm_object(app, d)
    } else {
        confirm(app, d)
    }
}

/// The value of field `key` within `range`.
pub(super) fn clamped(fields: &DialogFields, key: &str, (lo, hi): (f64, f64)) -> f64 {
    fields.number(key).unwrap_or(lo).clamp(lo, hi)
}

/// The values that number field `key` of a brush of type `ty` takes; `None` for a field that is no number of a custom
/// row.
fn number_range(ty: &str, key: &str) -> Option<(f64, f64)> {
    match ty {
        "bristle" => BRISTLE.iter().find(|(field, ..)| *field == key).map(|(_, _, range)| *range),
        "calligraphic" => {
            let of = key.strip_suffix("Variation");
            let at = CALLI.iter().position(|(field, ..)| *field == of.unwrap_or(key))?;
            if of.is_some() { Calligraphic::MAX_VARIATION.get(at).map(|max| (0.0, *max)) } else { Calligraphic::RANGES.get(at).copied() }
        }
        _ => brush_art_options::number_range(key),
    }
}

/// Sets number field `key` to `value` from outside its row, and refuses a value outside the row's range.
pub(super) fn set_number(f: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    let range = number_range(&string(f, "__type"), key).ok_or_else(|| FieldRefusal::Unknown.message(key))?;
    set_number_in(f, key, &value, range)
}

/// Sets field `key` of a row with a variation from outside the row: the menu of [`mode_key`] or a number.
pub(super) fn set_varied(f: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    match key.strip_suffix("Mode") {
        Some(of) => set_choice(f, key, &value, Variation::offered(of == "size").iter().map(|mode| mode.id())),
        None => set_number(f, key, value),
    }
}

/// The Calligraphic brush the fields describe.
fn calligraphic(d: &DialogFields) -> Calligraphic {
    let value = |i: usize| CALLI.get(i).zip(Calligraphic::RANGES.get(i)).map_or(0.0, |((key, ..), r)| clamped(d, key, *r));
    let variation =
        |i: usize| CALLI.get(i).zip(Calligraphic::MAX_VARIATION.get(i)).map_or(0.0, |((key, ..), max)| clamped(d, &variation_key(key), (0.0, *max)));
    let mode = |i: usize| CALLI.get(i).and_then(|(key, ..)| Variation::parse(&string(d, &mode_key(key)))).unwrap_or_default();
    Calligraphic { angle: value(0), roundness: value(1), size: value(2), variation: [0, 1, 2].map(variation), modes: Some([0, 1, 2].map(mode)) }
}

/// `brush.options` params from the fields.
fn params(d: &DialogFields) -> Value {
    match string(d, "__type").as_str() {
        "bristle" => {
            let mut p = json!({ "shape": string(d, "shape"), "size": clamped(d, "size", Bristle::SIZE_RANGE) });
            for (key, _, range) in BRISTLE {
                p[key] = json!(clamped(d, key, range));
            }
            p
        }
        "calligraphic" => serde_json::to_value(calligraphic(d)).unwrap_or_default(),
        _ => brush_art_options::params(d),
    }
}

/// The rows of Brush Options for brush type `ty`: the Name (not for Options of Selected Object, which
/// sets a path's settings, not the brush) and the type's own rows. `source` gives the previews the
/// resources (patterns, symbols…) the art uses, and `profiles` shows its colors.
fn rows(ty: &str, object: bool, size_source: Option<(&str, bool)>, source: &ArtSource, profiles: &OwnerProfiles, unit: UnitKind) -> Vec<Param> {
    let doc = Some(source.doc.clone());
    let mut rows = Vec::new();
    if !object {
        rows.push(Param::new("name", tl!("Name:"), ParamKind::text("")));
    }
    if let Some((source, can_use_profile)) = size_source {
        let mut choices = vec![("brush".into(), Label::from(tl!("Brush Settings")))];
        if can_use_profile {
            choices.push(("profile".into(), Label::from(tl!("Width Points/Profile"))));
        }
        if source == "mixed" {
            choices.push(("mixed".into(), Label::from(tl!("Mixed"))));
        }
        rows.push(Param::new("sizeSource", tl!("Size Source"), ParamKind::choice(choices, Some(source.into()))));
    }
    match ty {
        "bristle" => rows.extend(bristle_rows(doc, profiles, unit)),
        "calligraphic" => rows.extend(calligraphic_rows(doc, profiles)),
        _ => {
            rows.extend(brush_art_options::rows(ty, object, source, profiles));
            rows.push(preview_row(doc, profiles, ty));
        }
    }
    rows
}

/// The Calligraphic rows: the nib and stroke previews, then Angle, Roundness and Size.
fn calligraphic_rows(doc: Option<Arc<Document>>, profiles: &OwnerProfiles) -> Vec<Param> {
    let values = CALLI.into_iter().enumerate().filter_map(|(i, (key, label, suffix, decimals))| {
        let (range, max) = (*Calligraphic::RANGES.get(i)?, *Calligraphic::MAX_VARIATION.get(i)?);
        Some(variation_row(key, tl!(label).into(), suffix, decimals, range, max))
    });
    std::iter::once(preview_row(doc, profiles, "calligraphic")).chain(values).collect()
}

/// The Bristle rows: Shape (with a stroke preview per tip shape in its menu), Size in the
/// document's unit, the five sliders, then the stroke preview.
fn bristle_rows(doc: Option<Arc<Document>>, profiles: &OwnerProfiles, unit: UnitKind) -> Vec<Param> {
    let (lo, hi) = Bristle::SIZE_RANGE;
    let mut rows = vec![bristle_shape_row(), Param::new("size", tl!("Size:"), ParamKind::number(Some(lo), Some(hi), lo, 1.0, 1)).unit(unit)];
    rows.extend(BRISTLE.into_iter().map(|(key, label, range)| bristle_slider(key, tl!(label), range)));
    rows.push(preview_row(doc, profiles, "bristle"));
    rows
}

/// The Bristle Shape menu: each tip shape entry shows a miniature bristle stroke preview beside its
/// name in the dropdown and on the closed field.
fn bristle_shape_row() -> Param {
    let entries: Vec<Entry<String>> = SHAPES.into_iter().map(|(id, label)| Entry::new(id.to_string(), tl!(label))).collect();
    Param::custom("shape", tl!("Shape:"), move |ui, d, _| {
        let current = string(d, "shape");
        let shown = Select::new(tl!("Shape:"), Bind::given(current), &entries)
            .picture(|shape, cx, rect| {
                stroke_preview(
                    cx,
                    rect,
                    None,
                    "bristle",
                    json!({
                        "shape": shape,
                        "size": 10.0,
                        "length": 100.0,
                        "density": 50.0,
                        "thickness": 50.0,
                        "opacity": 75.0,
                        "stiffness": 50.0,
                    }),
                );
            })
            .picture_aspect(ThumbAspect::new(3, 1))
            .id_salt("shape")
            .show(ui);
        if let Some(picked) = shown.events.committed() {
            d.set("shape", picked.as_str());
        }
        shown.response.clone()
    })
    .opens_with("roundPoint")
    .on_set(|f: &mut DialogFields, key: &str, value: Value| set_choice(f, key, &value, SHAPES.iter().map(|(id, _)| *id)))
}

/// A Bristle slider, kept within `range` while typed or dragged. A value set from outside it past the range is
/// refused ([`set_number`]).
fn bristle_slider(key: &'static str, label: &'static str, range: (f64, f64)) -> Param {
    Param::custom(key, label, move |ui, d, _| {
        let shown = SliderField::new(label, Bind::given(clamped(d, key, range)), range.0..=range.1)
            .layout(SliderFieldLayout::Inline)
            .step(1.0)
            .typed_decimals(0)
            .unit_kind(UnitKind::Percent)
            .field_decimals(FieldDecimals::Fixed(0))
            .id_salt(key)
            .show(ui);
        if let Some(v) = shown.edit.events.landed() {
            d.set(key, *v);
        }
        shown.edit.response.clone()
    })
    .on_set(set_number)
}

/// One Calligraphic value: its number, the mode of its variation, and (enabled while the mode is not
/// Fixed) the variation's amount. Automation sets the three fields through the one row.
fn variation_row(key: &'static str, label: Label, suffix: &'static str, decimals: usize, range: (f64, f64), max: f64) -> Param {
    let (mode_id, variation_id) = (mode_key(key), variation_key(key));
    let entries: Vec<Entry<String>> = Variation::offered(key == "size").iter().map(|m| Entry::new(m.id().to_string(), tl!(m.label()))).collect();
    let companions = [mode_id.clone(), variation_id.clone()];
    let name = label.clone();
    Param::custom(key, label, move |ui, d, _| {
        let mode = string(d, &mode_id);
        let mut edits: Vec<(String, FieldValue)> = Vec::new();
        let spread = clamped(d, &variation_id, (0.0, max));
        // The help line under a Variation of 0 is longer than the field: the row then breaks at the dialog's line
        // length instead of making the dialog wider.
        let helped = mode != Variation::Fixed.id() && spread == 0.0;
        let row = if helped { Row::new().wrap(true) } else { controls_row() };
        let shown = row.show(ui, |ui, _| {
            let typed = NumberField::new(name.clone(), Bind::given(Some(clamped(d, key, range))))
                .range(range.0..=range.1)
                .unit(suffix)
                .fixed_decimals(decimals as _)
                .id_salt("value")
                .show(ui);
            if let Some(Some(v)) = typed.edit.events.landed() {
                edits.push((key.to_string(), FieldValue::Number(v.clamp(range.0, range.1))));
            }
            if let Some(picked) = Select::new(name.clone(), Bind::given(mode.clone()), &entries).id_salt("mode").show(ui).events.committed() {
                edits.push((mode_id.clone(), FieldValue::Text(picked.clone())));
            }
            let field = Field::new(tl!("Variation:")).id_salt("variation").sizing(Sizing::Content);
            super::variation::zero_variation_help(field, mode != Variation::Fixed.id(), spread).show(ui, |ui, _| {
                let typed = NumberField::new(tl!("Variation:"), Bind::given(Some(spread)))
                    .range(0.0..=max)
                    .unit(suffix)
                    .fixed_decimals(decimals as _)
                    .enabled(mode != Variation::Fixed.id())
                    .id_salt("amount")
                    .show(ui);
                if let Some(Some(v)) = typed.edit.events.landed() {
                    edits.push((variation_id.clone(), FieldValue::Number(v.clamp(0.0, max))));
                }
            });
        });
        for (field, value) in edits {
            d.set(field, value);
        }
        shown.output
    })
    .companions(companions)
    .on_set(set_varied)
}

/// The drawing whose resources the stroke preview paints with, as it was when the dialog opened, in the profiles the
/// drawing has now.
struct PreviewDrawing {
    /// The [`vectorcraft_render::color_settings_key`] of the profiles that `doc` shows its colors through.
    key: Option<u64>,
    doc: Arc<Document>,
}

impl PreviewDrawing {
    fn new(doc: Arc<Document>, profiles: &OwnerProfiles) -> Self {
        Self { key: profiles.last_known().map(|profiles| vectorcraft_render::color_settings_key(&profiles)), doc }
    }

    /// The drawing to paint with while its profiles are `profiles`: a new copy only once they changed.
    fn through(&mut self, profiles: &OwnerProfiles) -> Arc<Document> {
        if let Some(profiles) = profiles.last_known() {
            let key = Some(vectorcraft_render::color_settings_key(&profiles));
            if self.key != key {
                let settings = profiles.settings();
                let mut doc = Document::clone(&self.doc);
                doc.color_profiles = ColorProfiles { rgb: Some(settings.rgb.clone()), cmyk: Some(settings.cmyk.clone()) };
                self.doc = Arc::new(doc);
                self.key = key;
            }
        }
        self.doc.clone()
    }
}

/// Preview the stroke painted with the current brush settings and the resources of `doc`, in the colors that `profiles`
/// show them in. A Calligraphic brush also shows its nib. The preview of a brush made of art samples the Key Color.
fn preview_row(doc: Option<Arc<Document>>, profiles: &OwnerProfiles, ty: &str) -> Param {
    let key_color_fields: &[&str] = if matches!(ty, "calligraphic" | "bristle") { &[] } else { &brush_art_options::KEY_COLOR_FIELDS };
    let (ty, profiles) = (ty.to_owned(), profiles.clone());
    let drawing = doc.map(|doc| Mutex::new(PreviewDrawing::new(doc, &profiles)));
    Param::custom("preview", "", move |ui, d, _| {
        let doc = drawing.as_ref().map(|drawing| drawing.lock().unwrap_or_else(PoisonError::into_inner).through(&profiles));
        let nib = (ty == "calligraphic").then(|| calligraphic(d));
        let mut def = match &nib {
            Some(c) => serde_json::to_value(c).unwrap_or_default(),
            // The sampled Key Color reads through the document's profiles.
            None if ty != "bristle" => profiles.scoped(|| brush_art_options::edited_def(d)),
            None => params(d),
        };
        let sampling = doc.is_some() && flag(d, "keyColorPick") && string(d, "colorization") == "hueShift";
        if sampling && let Some(def) = def.as_object_mut() {
            // The eyedropper picks source colors. Scatter jitter normally recolors the art after colorization.
            def.insert("colorization".into(), json!(vectorcraft_brush::Colorization::None));
            if ty == "scatter" {
                for field in ["hue_jitter", "saturation_jitter", "brightness_jitter"] {
                    def.remove(field);
                }
            }
        }
        let doc = doc.as_deref();
        let stroke = if nib.is_some() { NIB_STROKE_SAMPLE } else { STROKE_SAMPLE };
        let extent = sample_extent(ui, stroke);
        let mut pictures = |ui: &mut Ui| {
            if let Some(c) = &nib {
                let extent = PictureSize::Sample(ThumbSize::Large);
                Picture::painter("", ratio(NIB_SAMPLE), |cx, rect| nib_preview(cx, rect, c)).extent(extent).show(ui);
            }
            let preview = Picture::painter(tl!("Brush Preview"), ratio(stroke), |cx, rect| stroke_preview(cx, rect, doc, &ty, def.clone()))
                .extent(extent)
                .show(ui);
            if sampling && let Some(doc) = doc {
                let sample =
                    ui.interact(preview.rect, preview.id.with("key-color-sample"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::Crosshair);
                sample.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Sample Key Color from Brush Preview")));
                if sample.clicked() {
                    let at = sample.interact_pointer_pos().unwrap_or_else(|| sample.rect.center());
                    let def = preview_definition(&ty, def.clone());
                    if let Some(color) = crate::panels::brushes::sample_definition(doc, &def, preview.rect, at, ui.ctx().pixels_per_point()) {
                        d.set("keyColor", FieldValue::Json(json!(color)));
                        d.set("keyColorPick", false);
                    }
                }
            }
        };
        let one_line = if nib.is_some() { samples_fit(ui, &[NIB_SAMPLE, stroke]) } else { samples_fit(ui, &[stroke]) };
        if one_line { Row::new().show(ui, |ui, _| pictures(ui)).output } else { sample_stack(extent).show(ui, |ui, _| pictures(ui)).output }
    })
    .companions(key_color_fields.iter().copied())
    .on_set(brush_art_options::set_key_color)
    .full_width()
}

/// The width and the height of the nib preview, as a ratio.
const NIB_SAMPLE: (u16, u16) = (10, 7);

/// The width and the height of the stroke preview beside the nib preview, as a ratio.
const NIB_STROKE_SAMPLE: (u16, u16) = (34, 10);

/// The width and the height of a stroke preview of its own, as a ratio.
const STROKE_SAMPLE: (u16, u16) = (48, 10);

/// The aspect of a picture `wide` to `high`.
pub(super) fn ratio((wide, high): (u16, u16)) -> ThumbAspect {
    ThumbAspect::new(wide, high)
}

/// Whether `ui` has the room for large samples of these ratios of width to height side by side.
fn samples_fit(ui: &Ui, samples: &[(u16, u16)]) -> bool {
    let tokens = &Env::of(ui).tokens;
    let pictures: f32 = samples.iter().map(|&(wide, high)| tokens.size.thumb.sample.lg * f32::from(wide) / f32::from(high)).sum();
    let gaps = tokens.space.gap.row * samples.len().saturating_sub(1) as f32;
    // A dialog as wide as its samples offers them their own width, less a rounding.
    pictures + gaps <= ui.available_width() + 0.5
}

/// The extent of a large sample of this ratio of width to height in `ui`: the width of the room where it is narrower
/// than the sample. The sample goes in a [`sample_stack`].
pub(super) fn sample_extent(ui: &Ui, sample: (u16, u16)) -> PictureSize {
    if samples_fit(ui, &[sample]) { PictureSize::Sample(ThumbSize::Large) } else { PictureSize::Fill }
}

/// The stack that holds a sample of `extent`: as wide as the room for a sample that fills it.
pub(super) fn sample_stack(extent: PictureSize) -> Stack<'static> {
    if extent == PictureSize::Fill { Stack::new().fill_width() } else { Stack::new() }
}

/// The row of a value's controls. A control that has no room beside the others goes on the next line.
pub(super) fn controls_row() -> Row {
    Row::new().wrap(true).wrap_width(WrapWidth::Room)
}

/// A stroke painted with the brush the fields describe (type `ty`, definition fields `def`), with
/// the resources (the patterns, symbols… its art uses) of `doc`.
pub(super) fn stroke_preview(cx: &ContentPainterCx, rect: Rect, doc: Option<&Document>, ty: &str, def: Value) {
    crate::panels::brushes::paint_definition(cx, rect, doc, &preview_definition(ty, def));
}

fn preview_definition(ty: &str, def: Value) -> Value {
    let mut def = match def {
        Value::Object(o) => o,
        _ => Map::new(),
    };
    def.insert("name".into(), json!("preview"));
    def.insert("type".into(), json!(ty));
    Value::Object(def)
}

/// The nib preview's paper, white like the brush previews'.
const NIB_PAPER: Color32 = Color32::WHITE;
/// The nib at the brush's values, black on the paper.
const NIB_INK: Color32 = Color32::BLACK;
/// The nib preview's center lines, a light gray on its white paper.
const NIB_GUIDE: Color32 = Color32::from_gray(220);
/// The nib preview's lightest and heaviest nibs, in a gray behind the black nib at the brush's values.
const NIB_RANGE: Color32 = Color32::from_gray(200);
/// The room the nib preview keeps between its largest nib and each edge, in points.
const NIB_MARGIN: f32 = 6.0;

/// The nib of `c` at its values (black), and — for values that vary — at their lightest and
/// heaviest (grey), on white like the brush previews, its largest nib filling the box.
fn nib_preview(cx: &ContentPainterCx, r: Rect, c: &Calligraphic) {
    let guide = Stroke::new(cx.stroke_width(StrokeWidth::Thin), NIB_GUIDE);
    cx.data_shapes([
        egui::Shape::rect_filled(r, 0.0, NIB_PAPER),
        egui::Shape::line_segment([pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)], guide),
        egui::Shape::line_segment([pos2(r.center().x, r.top()), pos2(r.center().x, r.bottom())], guide),
    ]);
    let values = [c.angle, c.roundness, c.size];
    let at = |sign: f64| -> [f64; 3] {
        let mut v = values;
        for (i, (x, mode)) in v.iter_mut().zip(c.modes()).enumerate() {
            let Some(&var) = c.variation.get(i) else { continue };
            if mode != Variation::Fixed {
                *x = Calligraphic::moved(i, *x, sign * var);
            }
        }
        v
    };
    let nibs = [at(-1.0), at(1.0), values];
    let largest = nibs.iter().map(|n| n[2]).fold(0.0, f64::max).max(1e-6);
    let scale = (r.height().min(r.width()) - 2.0 * NIB_MARGIN) / largest as f32;
    let mut shapes = Vec::with_capacity(nibs.len());
    for (k, [angle, round, size]) in nibs.into_iter().enumerate() {
        let fill = if k < 2 { NIB_RANGE } else { NIB_INK };
        let (a, b) = ((size as f32 * scale / 2.0).max(0.5), (size * round.clamp(1.0, 100.0) / 100.0) as f32 * scale / 2.0);
        let th = (angle as f32).to_radians();
        let (u, v) = (vec2(th.cos(), -th.sin()), vec2(th.sin(), th.cos()));
        let pts: Vec<egui::Pos2> = (0..48)
            .map(|i| {
                let s = i as f32 / 48.0 * std::f32::consts::TAU;
                r.center() + u * (a * s.cos()) + v * (b.max(0.5) * s.sin())
            })
            .collect();
        shapes.push(egui::Shape::convex_polygon(pts, fill, Stroke::NONE));
    }
    cx.data_shapes(shapes);
}

/// OK: edit the brush (and rename it). A name another brush has, or a new bristle brush name that
/// is too long, keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, d: &DialogFields) -> Result<(), String> {
    let name = string(d, "name").trim().to_string();
    let from = string(d, "__brush");
    let out = app.run("brush.options", json!({ "name": from, "newName": name, "params": params(d) }))?;
    if let Some(name) = out["name"].as_str() {
        crate::panels::brushes::renamed(app, &from, name);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
