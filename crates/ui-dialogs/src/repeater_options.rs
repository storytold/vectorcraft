//! Repeat Options for a Repeater: a form with Preview, OK and Cancel, as Radial, Grid and Mirror have. The dialog edits
//! the Repeater it opened on, in the drawing that opened it.

use std::sync::{Arc, Mutex, PoisonError};

use craft::ui::contract::{Bind, TooltipSpec};
use craft::ui::dialog::{DialogHost, DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value, json};
use vectorcraft_doc::repeater::HexLayout;
use vectorcraft_doc::{NodeId, NodeKind, RepeatKind};

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::form::{fields_of, json_of, label};
use crate::host::{HeldOptions, PreviewsOn, open_held_with, preview_canvas};
use crate::panels::repeater::sources::repeated_art;
use crate::panels::repeater::{
    FLIPS, MATCH_SHAPE, MAXIMUM_SCALE, MINIMUM_SCALE, RESIZE_COUNT, RESIZE_COUNT_TEMPLATE_NOTE, ROTATION, TONE_ROTATION, follows_boundary_path,
    hex_grids,
};
use crate::preview::LivePreview;

/// The dialog's key in the window's dialogs.
pub const KEY: &str = "repeaterOptions";
const COMMAND: &str = "object.repeater.options";

/// The open dialog, with the Repeater it edits, that Repeater's drawing (`uid` and `reverts`) and the drawing's
/// `history_restores`, after which the Repeater's id can name another one.
pub struct Open {
    id: DialogId,
    drawing: (u64, u64),
    restores: u64,
    node: NodeId,
    preview: Preview,
}

/// The open dialog's live preview, with the values its fields opened with and what its Extent, Hex Grid and Gap rows
/// last held.
#[derive(Clone)]
struct Preview {
    opened: Arc<Map<String, Value>>,
    live: Arc<Mutex<LivePreview>>,
    extents: Arc<Mutex<Extents>>,
    hex_edits: Arc<Mutex<HexEdits>>,
}

/// Opens the dialog on the first selected Repeater.
pub fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let info = app.session_mut().execute("object.repeater.info", &json!({})).map_err(|error| error.to_string())?;
    let node = info["repeaters"][0]["id"].as_u64().map(NodeId).ok_or_else(|| tl!("Select a Repeater.").to_owned())?;
    open_on(app, node)
}

/// Opens the dialog on the Repeater `node`. It replaces one that is already open, whose preview is rolled back before
/// the values are read. That one stays as it is when `node` is not a Repeater of the active document.
pub fn open_on(app: &mut VectorcraftApp, node: NodeId) -> Result<(), String> {
    let ctx = app.ui_ctx().ok_or_else(|| tl!("No window is open.").to_owned())?;
    let active = app.session().active().ok_or_else(|| tl!("No document is open.").to_owned())?;
    let (drawing, restores) = ((active.uid, active.reverts), active.history_restores);
    if repeated_art(&active.doc, node).is_none() {
        return Err(tl!("Select a Repeater.").to_owned());
    }
    if let Some(open) = app.open_dialogs_mut().repeater.take() {
        open.preview.roll_back(app);
    }
    let info = app.session_mut().execute("object.repeater.info", &json!({ "ids": [node.0] })).map_err(|error| error.to_string())?;
    let row = info["repeaters"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == node.0))
        .and_then(Value::as_object)
        .ok_or_else(|| tl!("Select a Repeater.").to_owned())?;
    let fields = fields(row, general_lengths(app));
    let initial = opening(&fields, row);
    let opened = Arc::new(json_of(&[], &initial));
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::new(&ctx, KEY, initial, move |values| {
        ParamDialog::new(KEY, tl!("Repeat Options"), fields.clone()).previews_on(true, canvas).values(Bind::bound(values))
    });
    let extents = Extents { seen: Extents::of(&opened), typed: [None, None] };
    let hex_edits = HexEdits { seen: HexEdits::of(&opened), since_off: false };
    let preview = Preview { opened, live: Arc::default(), extents: Arc::new(Mutex::new(extents)), hex_edits: Arc::new(Mutex::new(hex_edits)) };
    let (apply, close) = (preview.clone(), preview.clone());
    let commit = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !app.session().active().is_some_and(|doc| (doc.uid, doc.reverts) == drawing) {
            return Err(tl_later!("Return to the original drawing to apply the adjustment.").to_owned());
        }
        if !app.session().active().is_some_and(|doc| doc.history_restores == restores) {
            return Err(tl_later!("Reopen this dialog after Undo, Redo or a canceled edit.").to_owned());
        }
        let params = apply.params(node, &result.fields, kept_hex(app, node));
        let live = std::mem::take(&mut *apply.live.lock().unwrap_or_else(PoisonError::into_inner));
        live.commit(app, COMMAND, params).map(|_| ())
    };
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(move |app| close.roll_back(app));
    let id = open_held_with(app, dialog, commit, HeldOptions { cancel: Some(cancel), ..Default::default() })
        .ok_or_else(|| tl!("No window is open.").to_owned())?;
    app.open_dialogs_mut().repeater = Some(Open { id, drawing, restores, node, preview });
    Ok(())
}

/// The dialog's rows for the Repeater options `values`, with distances in `lengths`, in the order of the Repeater panel.
/// For a Grid, a section with the options only that layout reads comes first, with Rotation inside it.
fn fields(values: &Map<String, Value>, lengths: LengthUnits) -> Vec<Param> {
    let layout = values.get("geometry").and_then(Value::as_str).unwrap_or_default();
    let mut fields = if layout == "grid" {
        grid_fields(values, lengths)
    } else {
        let own_path = follows_boundary_path(layout, values.get("pathOptions").unwrap_or(&Value::Null));
        rotation(values).map(|row| if own_path { row.disabled() } else { row }).into_iter().collect()
    };
    fields.extend(slider(values, "copyRotation", tl!("Copy Rotation:"), -360.0, 360.0, UnitKind::Degrees));
    let modes = || vec![("none".to_owned(), tl!("None").into()), ("backdropContent".to_owned(), tl!("Backdrop Content").into())];
    fields.extend([("colorizer", tl!("Colorizer")), ("scaling", tl!("Scaling"))].into_iter().filter_map(|(key, label)| {
        let mode = values.get(key)?.as_str()?;
        Some(Param::new(key, label, ParamKind::choice(modes(), Some(mode.to_owned()))))
    }));
    let scale = |key, text| slider(values, key, text, 0.0, 1000.0, UnitKind::Percent).map(|row| row.enabled_when("scaling", "backdropContent"));
    fields.extend(scale("scaleMin", tl!(MINIMUM_SCALE)));
    fields.extend(scale("scaleMax", tl!(MAXIMUM_SCALE)));
    fields.extend(switch(values, "rotateByTone", tl!("Rotate by Tone")));
    let tone = slider(values, "toneRotation", tl!(TONE_ROTATION), -360.0, 360.0, UnitKind::Degrees);
    fields.extend(tone.map(|row| row.enabled_when("rotateByTone", true)));
    fields
}

/// The Rotation row, if `values` has a number for it.
fn rotation(values: &Map<String, Value>) -> Option<Param> {
    slider(values, "angle", tl!(ROTATION), -360.0, 360.0, UnitKind::Degrees)
}

/// The rows of the Grid layout, in a section of their own: the options only that layout reads, and Rotation.
fn grid_fields(values: &Map<String, Value>, lengths: LengthUnits) -> Vec<Param> {
    let mut fields = vec![Param::section(tl!("Grid"))];
    let number = |key: &str, text: &str| Some(Param::number(key, label(text), values.get(key)?.as_f64()?, 1.0, 3));
    fields.extend(number("extentW", tl!("Extent W:")).map(|row| row.length(lengths).beside_next()));
    fields.extend(number("extentH", tl!("Extent H:")).map(|row| row.length(lengths)));
    if let Some(hex) = values.get("hexGrid").and_then(Value::as_str) {
        let layouts = hex_grids().map(|(id, name)| (id.to_owned(), name.into())).to_vec();
        fields.push(Param::new("hexGrid", label(tl!("Hex Grid:")), ParamKind::choice(layouts, Some(hex.to_owned()))));
        let on = hex_grids().into_iter().map(|(id, _)| id).filter(|id| *id != "none");
        let gap = values.get("hexGap").and_then(Value::as_f64).unwrap_or(0.0);
        fields.push(Param::number("hexGap", label(tl!("Gap:")), gap, 1.0, 3).length(lengths).visible_when_in("hexGrid", on));
    }
    // A hex grid sets the spaces and shifts and keeps Fixed Tile Count off, so their rows are hidden with it on.
    let spacing = |row: Param| row.visible_when("hexGrid", "none");
    fields.extend(number("spaceX", tl!("Space X:")).map(|row| spacing(row.length(lengths).beside_next())));
    fields.extend(number("spaceY", tl!("Space Y:")).map(|row| spacing(row.length(lengths))));
    let shift = |key, text| number(key, text).map(|row| spacing(row.bounds(Some(-1000.0), Some(1000.0)).unit(UnitKind::Percent)));
    fields.extend(shift("shiftX", tl!("Shift X:")).map(Param::beside_next));
    fields.extend(shift("shiftY", tl!("Shift Y:")));
    fields.extend(slider(values, "content", tl!("Content:"), 0.0, 1000.0, UnitKind::Percent));
    // A hex grid that matches its shape sets the angle, so the Rotation row is hidden with it on.
    let own_angle = hex_grids().into_iter().map(|(id, _)| id).filter(|id| *id != MATCH_SHAPE);
    fields.extend(rotation(values).map(|row| row.visible_when_in("hexGrid", own_angle)));
    fields.extend(switch(values, "fixedTileCount", tl!("Fixed Tile Count")).map(spacing));
    fields.extend(switch(values, "verticalFirst", tl!("Vertical First")));
    let has_template = values.get("templateAreas").and_then(Value::as_u64).is_some_and(|areas| areas > 0);
    let stretches = || TooltipSpec::new(tl!(RESIZE_COUNT)).disabled_text(tl!(RESIZE_COUNT_TEMPLATE_NOTE));
    fields.extend(
        switch(values, "resizeChangesCount", tl!(RESIZE_COUNT)).map(|row| if has_template { row.disabled().tooltip(stretches()) } else { row }),
    );
    fields.extend(FLIPS.iter().filter_map(|(key, text, ..)| switch(values, key, tl!(text))));
    fields.push(Param::section_end("gridEnd"));
    fields
}

/// A slider row for the option `key`, named by `text` without its colon, if `values` has a number for it.
fn slider(values: &Map<String, Value>, key: &str, text: &'static str, lo: f64, hi: f64, unit: UnitKind) -> Option<Param> {
    let value = values.get(key)?.as_f64()?;
    Some(Param::new(key, label(text), ParamKind::range(lo, hi, value, SliderScale::Linear)).unit(unit))
}

/// A check box row for the option `key`, if `values` has true or false for it.
fn switch(values: &Map<String, Value>, key: &str, text: &'static str) -> Option<Param> {
    Some(Param::new(key, text, ParamKind::bool(values.get(key)?.as_bool()?)))
}

/// The values of the options `fields` edits. The dialog holds no other option of the Repeater.
fn opening(fields: &[Param], values: &Map<String, Value>) -> DialogFields {
    let edited = fields.iter().filter_map(|field| Some((field.key.clone(), values.get(&field.key)?.clone()))).collect();
    fields_of(fields, &edited)
}

/// The options of the Extent rows.
const EXTENTS: [&str; 2] = ["extentW", "extentH"];

/// The options of the Hex Grid and Gap rows.
const HEX: [&str; 2] = ["hexGrid", "hexGap"];

/// The values the Extent rows showed at the last pass, and the ones that were typed into them. The rows show the
/// previewed cell, which a hex grid fits inside the typed values, and the typed values with Preview off. An edit made with a hex grid on sets the cell's size
/// alone, so it drops a typed value of the other row that did not change in the same pass.
#[derive(Default)]
struct Extents {
    seen: [Option<Value>; 2],
    typed: [Option<Value>; 2],
}

impl Extents {
    fn of(values: &Map<String, Value>) -> [Option<Value>; 2] {
        EXTENTS.map(|key| values.get(key).cloned())
    }
}

/// The values the Hex Grid and Gap rows showed at the last pass, and whether one changed since the Repeater last had a
/// hex grid without the preview.
struct HexEdits {
    seen: [Option<Value>; 2],
    since_off: bool,
}

impl HexEdits {
    fn of(values: &Map<String, Value>) -> [Option<Value>; 2] {
        HEX.map(|key| values.get(key).cloned())
    }

    /// Records the rows' values in `values` and tracks edits while the Repeater has no hex grid without the preview.
    fn update(&mut self, values: &Map<String, Value>, hex_kept: Option<HexLayout>) {
        let now = Self::of(values);
        self.since_off = hex_kept.is_none() && (self.since_off || now != self.seen);
        self.seen = now;
    }
}

/// Whether the dialog values `values` have a hex grid on.
fn hex_on(values: &Map<String, Value>) -> bool {
    values.get("hexGrid").is_some_and(|hex| hex != "none")
}

/// The hex grid layout of the Repeater `node` in the document the preview starts from.
fn kept_hex(app: &VectorcraftApp, node: NodeId) -> Option<HexLayout> {
    let doc = app.session().active().map(|state| state.interaction.as_ref().map_or(&state.doc, |interaction| &interaction.doc));
    let NodeKind::Repeat(spec) = &doc?.node(node)?.kind else { return None };
    let RepeatKind::Repeater(grid) = &spec.kind else { return None };
    grid.hex.map(|hex| hex.layout)
}

impl Preview {
    /// Takes the live preview off its drawing.
    fn roll_back(&self, app: &mut VectorcraftApp) {
        let live = std::mem::take(&mut *self.live.lock().unwrap_or_else(PoisonError::into_inner));
        live.cancel(app);
    }

    /// The params that give the Repeater `node` the dialog's values that differ from the opening ones. An option at its
    /// opening value stays out, so an edit a command makes to it while the dialog is open is kept. The values of the
    /// rows that the Hex Grid choice hides stay out too. An extent goes in as it was typed, and with a hex grid on also
    /// at its opening value, since the preview can change the cell's size. When the Repeater has no hex grid without the
    /// preview (`hex_kept` is None), the Hex Grid choice and the Gap both go in if either differs from its opening
    /// value or was edited since the hex grid went off, also back to that value.
    fn params(&self, node: NodeId, fields: &DialogFields, hex_kept: Option<HexLayout>) -> Value {
        let mut params = json_of(&[], fields);
        let hex = hex_on(&params);
        let matched = params.get("hexGrid").is_some_and(|hex| hex == MATCH_SHAPE);
        let hidden: &[&str] = if matched {
            &["spaceX", "spaceY", "shiftX", "shiftY", "fixedTileCount", "angle"]
        } else if hex {
            &["spaceX", "spaceY", "shiftX", "shiftY", "fixedTileCount"]
        } else {
            &["hexGap"]
        };
        let mut extents = self.extents.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Extents::of(&params);
        if hex && now != extents.seen {
            extents.typed = [None, None];
        }
        for i in 0..EXTENTS.len() {
            if now[i] != extents.seen[i] {
                extents.typed[i].clone_from(&now[i]);
            }
        }
        extents.seen = now;
        for (key, typed) in EXTENTS.iter().zip(&extents.typed) {
            params.remove(*key);
            params.extend(typed.clone().map(|typed| ((*key).to_owned(), typed)));
        }
        let mut hex_edits = self.hex_edits.lock().unwrap_or_else(PoisonError::into_inner);
        hex_edits.update(&params, hex_kept);
        let starts_hex = hex && hex_kept.is_none() && (hex_edits.since_off || hex_edits.seen != HexEdits::of(&self.opened));
        params.retain(|key, value| {
            let key = key.as_str();
            let sent = self.opened.get(key) != Some(value) || (hex && EXTENTS.contains(&key)) || (starts_hex && HEX.contains(&key));
            sent && !hidden.contains(&key)
        });
        // Ask for the current match when fitting the cell again so the command refuses a shape that is no longer a hexagon.
        if matched && hex_kept == Some(HexLayout::MatchShape) && ["hexGap", "extentW", "extentH"].iter().any(|key| params.contains_key(*key)) {
            params.entry("hexGrid".to_owned()).or_insert_with(|| json!(MATCH_SHAPE));
        }
        params.insert("ids".to_owned(), json!([node.0]));
        Value::Object(params)
    }

    /// Shows the previewed cell of the Repeater `node` in the Extent rows.
    fn show_cell(&self, app: &VectorcraftApp, node: NodeId) {
        let Some(NodeKind::Repeat(spec)) = app.session().active().and_then(|state| state.doc.node(node)).map(|node| &node.kind) else { return };
        let RepeatKind::Repeater(grid) = &spec.kind else { return };
        self.show(app, [grid.extent_w, grid.extent_h].map(|side| Some(json!(side))));
    }

    /// Shows the typed extents in the Extent rows, and the opening ones in the rows without a typed one.
    fn show_typed(&self, app: &VectorcraftApp) {
        let mut sides = self.extents.lock().unwrap_or_else(PoisonError::into_inner).typed.clone();
        for (side, key) in sides.iter_mut().zip(EXTENTS) {
            *side = side.take().or_else(|| self.opened.get(key).cloned());
        }
        self.show(app, sides);
    }

    /// Sets the Extent rows to `sides`, without counting that as an edit.
    fn show(&self, app: &VectorcraftApp, sides: [Option<Value>; 2]) {
        let (Some(host), Some(ctx)) = (app.dialogs(), app.ui_ctx()) else { return };
        host.with(|host| {
            let values = |host: &DialogHost| host.get_by_id::<HostedParamDialog>(dialog_id(KEY)).map(|dialog| json_of(&[], dialog.fields()));
            let mut extents = self.extents.lock().unwrap_or_else(PoisonError::into_inner);
            for ((key, seen), side) in EXTENTS.into_iter().zip(&extents.seen).zip(sides) {
                if let (Some(seen), Some(side)) = (seen, side)
                    && seen.as_f64() != side.as_f64()
                {
                    // The row keeps its value when it does not take this one.
                    let _ = host.set_json_field(&ctx, dialog_id(KEY), key, side);
                }
            }
            if let Some(values) = values(host) {
                extents.seen = Extents::of(&values);
            }
        });
    }
}

/// Previews the open dialog's values, and cancels the dialog once its drawing is not the active one, its Repeater is
/// gone or Undo or Redo took the drawing to another history step.
pub fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(open) = app.open_dialogs_mut().repeater.take() else { return };
    let Some(host) = app.dialogs() else { return };
    let (node, preview) = (open.node, &open.preview);
    let there = app.session().active().is_some_and(|state| {
        (state.uid, state.reverts) == open.drawing && state.history_restores == open.restores && repeated_art(&state.doc, node).is_some()
    });
    if !there {
        host.with(|host| host.cancel_by_id(ctx, open.id));
        return;
    }
    let hex_kept = kept_hex(app, node);
    let settings = host.with(|host| {
        host.get_by_id::<HostedParamDialog>(open.id).map(|dialog| (dialog.is_previewing(), preview.params(node, dialog.fields(), hex_kept)))
    });
    let Some((on, params)) = settings else { return };
    let mut live = std::mem::take(&mut *preview.live.lock().unwrap_or_else(PoisonError::into_inner));
    if let Some(Ok(_)) = live.run(app, on, "Repeat Options", COMMAND, &params) {
        preview.show_cell(app, node);
    } else if !on {
        preview.show_typed(app);
    }
    live.keep_outside_edits(app);
    *preview.live.lock().unwrap_or_else(PoisonError::into_inner) = live;
    app.open_dialogs_mut().repeater = Some(open);
}

#[cfg(test)]
mod tests;
