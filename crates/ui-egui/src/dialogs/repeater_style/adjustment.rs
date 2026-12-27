//! Preview geometry adjustments on the drawing that opened Repeater Style.

use std::sync::{Arc, Mutex, PoisonError};

use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogHost, DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{NodeId, NodeKind, RepeatKind};

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::dialogs::form::{fields_of, json_of, label};
use crate::dialogs::host::{HeldOptions, PreviewsOn, open_held_with, preview_canvas};
use crate::dialogs::preview::LivePreview;
use crate::panels::repeater::{FLIPS, RESIZE_COUNT, hex_grids};

pub(super) const OPEN: &str = "ui.repeaterAdjustment";
pub(crate) const KEY: &str = "repeaterAdjustment";
const COMMAND: &str = "object.repeater.options";

/// The open dialog's live preview, with the values its fields opened with and what its Extent, Hex Grid and Gap rows
/// last held.
#[derive(Clone)]
pub(super) struct Preview {
    opened: Arc<Map<String, Value>>,
    live: Arc<Mutex<LivePreview>>,
    extents: Arc<Mutex<Extents>>,
    hex_edits: Arc<Mutex<HexEdits>>,
}

pub(super) fn open(app: &mut VectorcraftApp, drawing: (u64, u64), node: NodeId, parent: DialogId) -> Result<Preview, String> {
    let ctx = app.ui_ctx.clone().ok_or_else(|| tl!("No window is open.").to_owned())?;
    let info = app.session.execute("object.repeater.info", &json!({ "ids": [node.0] })).map_err(|error| error.to_string())?;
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
        ParamDialog::new(KEY, tl!("Repeater Adjustment"), fields.clone()).previews_on(true, canvas).values(Bind::bound(values))
    });
    let extents = Extents { seen: Extents::of(&opened), typed: [None, None] };
    let hex_edits = HexEdits { seen: HexEdits::of(&opened), since_off: false };
    let preview = Preview { opened, live: Arc::default(), extents: Arc::new(Mutex::new(extents)), hex_edits: Arc::new(Mutex::new(hex_edits)) };
    let (apply, close) = (preview.clone(), preview.live.clone());
    let commit = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !app.session.active().is_some_and(|doc| (doc.uid, doc.reverts) == drawing) {
            return Err(tl!("Return to the original drawing to apply the adjustment.").to_owned());
        }
        let params = apply.params(node, &result.fields, has_hex(app, node));
        let live = std::mem::take(&mut *apply.live.lock().unwrap_or_else(PoisonError::into_inner));
        live.commit(app, COMMAND, params).map(|_| ())
    };
    let cancel = Box::new(move |app: &mut VectorcraftApp| {
        let preview = std::mem::take(&mut *close.lock().unwrap_or_else(PoisonError::into_inner));
        preview.cancel(app);
    });
    open_held_with(app, dialog, commit, HeldOptions { parent: Some(parent), cancel: Some(cancel) })
        .ok_or_else(|| tl!("No window is open.").to_owned())?;
    Ok(preview)
}

/// The dialog's rows for the Repeater options `values`, with distances in `lengths`. The options only the Grid layout
/// reads come first, and only for a Grid.
fn fields(values: &Map<String, Value>, lengths: LengthUnits) -> Vec<Param> {
    let mut fields = if values.get("geometry").and_then(Value::as_str) == Some("grid") { grid_fields(values, lengths) } else { vec![] };
    let modes = || vec![("none".to_owned(), tl!("None").into()), ("backdropContent".to_owned(), tl!("Backdrop Content").into())];
    fields.extend([("scaling", tl!("Scaling")), ("colorizer", tl!("Colorizer"))].into_iter().filter_map(|(key, label)| {
        let mode = values.get(key)?.as_str()?;
        Some(Param::new(key, label, ParamKind::choice(modes(), Some(mode.to_owned()))))
    }));
    fields.extend(switch(values, "rotateByTone", tl!("Rotate by Tone")));
    fields.extend(
        [
            ("angle", tl!("Rotation"), -360.0, 360.0, UnitKind::Degrees),
            ("copyRotation", tl!("Copy Rotation"), -360.0, 360.0, UnitKind::Degrees),
            ("scaleMin", tl!("Minimum Scale"), 0.0, 1000.0, UnitKind::Percent),
            ("scaleMax", tl!("Maximum Scale"), 0.0, 1000.0, UnitKind::Percent),
            ("toneRotation", tl!("Rotation by Tone"), -360.0, 360.0, UnitKind::Degrees),
        ]
        .into_iter()
        .filter_map(|(key, label, lo, hi, unit)| slider(values, key, label, lo, hi, unit)),
    );
    fields
}

/// The rows of the options only the Grid layout reads, in a section of their own.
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
    fields.extend(slider(values, "content", tl!("Content"), 0.0, 1000.0, UnitKind::Percent));
    fields.extend(switch(values, "fixedTileCount", tl!("Fixed Tile Count")).map(spacing));
    fields.extend(switch(values, "verticalFirst", tl!("Vertical First")));
    // Resizing a Repeater that has a template always stretches its copies.
    if values.get("templateAreas").and_then(Value::as_u64).is_none_or(|areas| areas == 0) {
        fields.extend(switch(values, "resizeChangesCount", tl!(RESIZE_COUNT)));
    }
    fields.extend(FLIPS.iter().filter_map(|(key, text, ..)| switch(values, key, tl!(text))));
    fields.push(Param::section_end("gridEnd"));
    fields
}

/// A slider row for the option `key`, if `values` has a number for it.
fn slider(values: &Map<String, Value>, key: &str, text: &'static str, lo: f64, hi: f64, unit: UnitKind) -> Option<Param> {
    let value = values.get(key)?.as_f64()?;
    Some(Param::new(key, text, ParamKind::range(lo, hi, value, SliderScale::Linear)).unit(unit))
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

    /// Records the rows' values in `values`, with `hex_kept` true while the Repeater has a hex grid without the preview.
    fn update(&mut self, values: &Map<String, Value>, hex_kept: bool) {
        let now = Self::of(values);
        self.since_off = !hex_kept && (self.since_off || now != self.seen);
        self.seen = now;
    }
}

/// Whether the dialog values `values` have a hex grid on.
fn hex_on(values: &Map<String, Value>) -> bool {
    values.get("hexGrid").is_some_and(|hex| hex != "none")
}

/// Whether the Repeater `node` has a hex grid in the document the preview starts from.
fn has_hex(app: &VectorcraftApp, node: NodeId) -> bool {
    let doc = app.session.active().map(|state| state.interaction.as_ref().map_or(&state.doc, |interaction| &interaction.doc));
    let Some(NodeKind::Repeat(spec)) = doc.and_then(|doc| doc.node(node)).map(|node| &node.kind) else { return false };
    matches!(&spec.kind, RepeatKind::Repeater(grid) if grid.hex.is_some())
}

impl Preview {
    /// The params that give the Repeater `node` the dialog's values that differ from the opening ones. An option at its
    /// opening value stays out, so an edit a command makes to it while the dialog is open is kept. The values of the
    /// rows that the Hex Grid choice hides stay out too. An extent goes in as it was typed, and with a hex grid on also
    /// at its opening value, since the preview can change the cell's size. When the Repeater has no hex grid without the
    /// preview (`hex_kept` is false), the Hex Grid choice and the Gap both go in if either differs from its opening
    /// value or was edited since the hex grid went off, also back to that value.
    fn params(&self, node: NodeId, fields: &DialogFields, hex_kept: bool) -> Value {
        let mut params = json_of(&[], fields);
        let hex = hex_on(&params);
        let hidden: &[&str] = if hex { &["spaceX", "spaceY", "shiftX", "shiftY", "fixedTileCount"] } else { &["hexGap"] };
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
        let starts_hex = hex && !hex_kept && (hex_edits.since_off || hex_edits.seen != HexEdits::of(&self.opened));
        params.retain(|key, value| {
            let key = key.as_str();
            let sent = self.opened.get(key) != Some(value) || (hex && EXTENTS.contains(&key)) || (starts_hex && HEX.contains(&key));
            sent && !hidden.contains(&key)
        });
        params.insert("ids".to_owned(), json!([node.0]));
        Value::Object(params)
    }

    /// Shows the previewed cell of the Repeater `node` in the Extent rows.
    fn show_cell(&self, app: &VectorcraftApp, node: NodeId) {
        let Some(NodeKind::Repeat(spec)) = app.session.active().and_then(|state| state.doc.node(node)).map(|node| &node.kind) else { return };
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
        let (Some(host), Some(ctx)) = (app.dialogs(), app.ui_ctx.as_ref()) else { return };
        host.with(|host| {
            let values = |host: &DialogHost| host.get_by_id::<HostedParamDialog>(dialog_id(KEY)).map(|dialog| json_of(&[], dialog.fields()));
            let mut extents = self.extents.lock().unwrap_or_else(PoisonError::into_inner);
            for ((key, seen), side) in EXTENTS.into_iter().zip(&extents.seen).zip(sides) {
                if let (Some(seen), Some(side)) = (seen, side)
                    && seen.as_f64() != side.as_f64()
                {
                    // The row keeps its value when it does not take this one.
                    let _ = host.set_json_field(ctx, dialog_id(KEY), key, side);
                }
            }
            if let Some(values) = values(host) {
                extents.seen = Extents::of(&values);
            }
        });
    }
}

pub(super) fn pump(app: &mut VectorcraftApp, node: NodeId, preview: Preview) {
    let hex_kept = has_hex(app, node);
    let settings = app.dialogs().and_then(|host| {
        host.with(|host| {
            host.get_by_id::<HostedParamDialog>(dialog_id(KEY))
                .map(|dialog| (dialog.is_previewing(), preview.params(node, dialog.fields(), hex_kept)))
        })
    });
    if let Some((on, params)) = settings {
        let mut live = std::mem::take(&mut *preview.live.lock().unwrap_or_else(PoisonError::into_inner));
        if let Some(Ok(_)) = live.run(app, on, "Repeater Adjustment", COMMAND, &params) {
            preview.show_cell(app, node);
        } else if !on {
            preview.show_typed(app);
        }
        live.keep_outside_edits(app);
        *preview.live.lock().unwrap_or_else(PoisonError::into_inner) = live;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_options_are_offered_only_for_the_grid_layout() {
        let mut row = json!({
            "extentW": 20.0, "extentH": 10.0, "spaceX": 5.0, "spaceY": 2.5, "shiftX": 0.0, "shiftY": 0.0, "content": 100.0,
            "fixedTileCount": false, "verticalFirst": false, "resizeChangesCount": false, "flipRowsHorizontal": false, "flipRowsVertical": false,
            "flipColumnsHorizontal": false, "flipColumnsVertical": false, "angle": 0.0, "hexGrid": "none",
        });
        let grid_only: Vec<String> = row.as_object().unwrap().keys().filter(|key| *key != "angle").cloned().collect();
        let points = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
        for (geometry, offered) in [("grid", true), ("alongPath", false), ("sunflower", false), ("recursion", false)] {
            row["geometry"] = json!(geometry);
            let keys: Vec<String> = fields(row.as_object().unwrap(), points).into_iter().map(|p| p.key).collect();
            for key in &grid_only {
                assert_eq!(keys.contains(key), offered, "{geometry} {key}: {keys:?}");
            }
            assert!(keys.iter().any(|key| key == "angle"), "{geometry}: {keys:?}");
        }
    }
}
