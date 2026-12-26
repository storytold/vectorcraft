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
const KEY: &str = "repeaterAdjustment";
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
    use craft::behavior::Mixed;
    use craft::ui::dialog::HeldOk;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    /// The window's dialogs over a Grid Repeater of a 20 × 10 source, with Adjustment open on it after `options`.
    fn adjusting(options: Value) -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", options).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            app.ui_ctx = Some(ui.ctx().clone());
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            crate::dialogs::host::pump(app, ui.ctx());
        });
        super::super::open(&mut panel.app()).unwrap();
        panel.frame();
        reopen(&mut panel);
        panel
    }

    fn reopen(panel: &mut Panel) {
        panel.click("Adjustment…");
        panel.frame();
        assert!(is_open(panel));
    }

    fn is_open(panel: &Panel) -> bool {
        panel.app().dialogs().unwrap().with(|host| host.open_serial(dialog_id(KEY)).is_some())
    }

    fn option(panel: &Panel, key: &str) -> Value {
        panel.app().session.execute("object.repeater.info", &json!({})).unwrap()["repeaters"][0][key].clone()
    }

    fn steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    /// Sets the field `key` of the dialog and shows its preview.
    fn set(panel: &mut Panel, key: &str, value: Value) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.set_json_field(&ctx, dialog_id(KEY), key, value)).unwrap();
        panel.frame();
        panel.frame();
    }

    fn ok(panel: &mut Panel) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KEY)));
        panel.frame();
        panel.frame();
    }

    fn cancel(panel: &mut Panel) {
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, dialog_id(KEY)));
        panel.frame();
        panel.frame();
    }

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

    #[test]
    fn grid_options_preview_and_apply_as_one_undo_step() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        let changes = [
            ("extentW", json!(30.0)),
            ("extentH", json!(15.0)),
            ("spaceX", json!(-4.0)),
            ("spaceY", json!(6.0)),
            ("shiftX", json!(50.0)),
            ("shiftY", json!(-25.0)),
            ("content", json!(80.0)),
            ("fixedTileCount", json!(true)),
            ("verticalFirst", json!(true)),
            ("resizeChangesCount", json!(true)),
            ("flipRowsHorizontal", json!(true)),
            ("flipRowsVertical", json!(true)),
            ("flipColumnsHorizontal", json!(true)),
            ("flipColumnsVertical", json!(true)),
        ];
        for (key, value) in &changes {
            set(&mut panel, key, value.clone());
            assert_eq!(option(&panel, key), *value, "the preview shows {key}");
        }
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(steps(&panel), undo + 1);
        for (key, value) in &changes {
            assert_eq!(option(&panel, key), *value, "OK keeps {key}");
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(panel.app().session.active().unwrap().doc, before);
    }

    /// A hex grid chosen after an edit to a space or Fixed Tile Count sets them itself: the rows are hidden and their
    /// values stay out of the command.
    #[test]
    fn a_hex_grid_replaces_the_spaces_and_shifts() {
        let mut panel = adjusting(json!({}));
        let undo = steps(&panel);
        set(&mut panel, "spaceX", json!(40.0));
        set(&mut panel, "fixedTileCount", json!(true));
        assert!(!panel.shows("Gap"));
        set(&mut panel, "hexGrid", json!("hexByRow"));
        assert!(panel.shows("Gap"));
        for name in ["Space X", "Space Y", "Shift X", "Shift Y", "Fixed Tile Count"] {
            assert!(!panel.shows(name), "{name}");
        }
        set(&mut panel, "hexGap", json!(3.0));
        let shown = |panel: &Panel| ["hexGrid", "hexGap", "spaceX", "shiftX", "fixedTileCount"].map(|key| option(panel, key));
        let hex = [json!("hexByRow"), json!(3.0), json!(3.0), json!(50.0), json!(false)];
        assert_eq!(shown(&panel), hex, "the preview");
        ok(&mut panel);
        assert_eq!(shown(&panel), hex);
        assert_eq!(steps(&panel), undo + 1);

        // Choosing None again keeps the spacing the hex grid left.
        reopen(&mut panel);
        set(&mut panel, "hexGap", json!(5.0));
        set(&mut panel, "hexGrid", json!("none"));
        assert!(panel.shows("Space X") && !panel.shows("Gap"));
        ok(&mut panel);
        assert_eq!((option(&panel, "hexGrid"), option(&panel, "spaceX")), (json!("none"), json!(3.0)));
        assert_eq!(option(&panel, "hexGap"), Value::Null);
    }

    /// A command that sets a space turns the hex grid off while the dialog still shows it. An edit to the Gap or to the
    /// Hex Grid choice then turns it on again with the values shown.
    #[test]
    fn a_hex_edit_after_a_command_turned_the_hex_grid_off_sends_the_choice_and_the_gap() {
        for preview in [false, true] {
            for (key, value, shown) in
                [("hexGap", json!(3.0), (json!("auto"), json!(3.0))), ("hexGrid", json!("hexByRow"), (json!("hexByRow"), json!(2.0)))]
            {
                let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
                if !preview {
                    panel.click("Preview");
                    panel.frame();
                }
                panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
                panel.frame();
                assert_eq!(option(&panel, "hexGrid"), json!("none"), "{key}, preview {preview}");
                set(&mut panel, key, value);
                ok(&mut panel);
                assert!(!is_open(&panel), "{key}, preview {preview}: OK is not refused");
                assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), shown, "{key}, preview {preview}");
            }
        }
    }

    /// Choosing the opening Hex Grid choice again after a command turned the hex grid off turns it back on. Going back to
    /// it before the command leaves the command's space.
    #[test]
    fn a_hex_choice_set_back_to_its_opening_value_turns_the_hex_grid_on_after_a_command() {
        let off = |panel: &mut Panel| {
            panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
            panel.frame();
            assert_eq!(option(panel, "hexGrid"), json!("none"), "the command");
        };
        for edited_after in [true, false] {
            let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
            panel.click("Preview");
            panel.frame();
            set(&mut panel, "hexGrid", json!("hexByRow"));
            if edited_after {
                off(&mut panel);
                set(&mut panel, "hexGrid", json!("auto"));
            } else {
                set(&mut panel, "hexGrid", json!("auto"));
                off(&mut panel);
            }
            ok(&mut panel);
            assert!(!is_open(&panel), "edited after the command: {edited_after}");
            let shown = ["hexGrid", "hexGap", "spaceX"].map(|key| option(&panel, key));
            let space = if edited_after { [json!("auto"), json!(2.0)] } else { [json!("none"), Value::Null] };
            assert_eq!(shown[..2], space, "edited after the command: {edited_after}");
            assert_eq!(shown[2] == json!(12.0), !edited_after, "{}", shown[2]);
        }
    }

    /// With the hex grid still on, a gap that a command set while the dialog was open stays when only the choice is edited.
    #[test]
    fn a_hex_choice_keeps_the_gap_a_command_set() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({ "hexGrid": "auto", "hexGap": 2.0 }));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            panel.app().run("object.repeater.options", json!({ "hexGap": 4.0 })).unwrap();
            panel.frame();
            set(&mut panel, "hexGrid", json!("hexByRow"));
            ok(&mut panel);
            assert_eq!((option(&panel, "hexGrid"), option(&panel, "hexGap")), (json!("hexByRow"), json!(4.0)), "preview {preview}");
        }
    }

    /// Two extents edited before the hex grid was chosen hold the cell inside them, and the rows show the cell.
    #[test]
    fn a_hex_grid_shows_the_cell_that_fits_two_edited_extents() {
        let mut panel = adjusting(json!({}));
        set(&mut panel, "extentW", json!(40.0));
        set(&mut panel, "extentH", json!(40.0));
        set(&mut panel, "hexGrid", json!("auto"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!((panel.value("Extent W").as_deref(), panel.value("Extent H").as_deref()), (Some("40 pt"), Some("20 pt")));
        // The typed height comes back with the hex grid off.
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!((option(&panel, "extentH"), panel.value("Extent H").as_deref()), (json!(40.0), Some("40 pt")));
        set(&mut panel, "hexGrid", json!("auto"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
    }

    /// Extents set in one pass with the hex grid both hold the cell: 40 by 15 fits a 2:1 source at 30 by 15.
    #[test]
    fn extents_set_together_with_a_hex_grid_both_hold_the_cell() {
        let mut panel = adjusting(json!({}));
        let ctx = panel.ctx().clone();
        panel.app().dialogs().unwrap().with(|host| {
            for (key, value) in [("extentW", json!(40.0)), ("extentH", json!(15.0)), ("hexGrid", json!("auto"))] {
                host.set_json_field(&ctx, dialog_id(KEY), key, value).unwrap();
            }
        });
        panel.frame();
        panel.frame();
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(30.0), json!(15.0)));
    }

    /// With Preview off the rows show the extents that OK applies.
    #[test]
    fn turning_the_preview_off_shows_the_typed_extents() {
        let mut panel = adjusting(json!({}));
        set(&mut panel, "extentW", json!(40.0));
        set(&mut panel, "extentH", json!(40.0));
        set(&mut panel, "hexGrid", json!("auto"));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        panel.click_role("Preview", craft::ui::contract::Role::CHECK_BOX);
        panel.frame();
        assert_eq!((option(&panel, "extentH"), panel.value("Extent H").as_deref()), (json!(10.0), Some("40 pt")));
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!(panel.value("Extent H").as_deref(), Some("40 pt"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(40.0)));
    }

    #[test]
    fn turning_a_hex_grid_back_off_restores_unedited_extents() {
        let mut panel = adjusting(json!({ "extentW": 40, "extentH": 40 }));
        let undo = steps(&panel);
        set(&mut panel, "hexGrid", json!("hexByColumn"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(20.0)));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        set(&mut panel, "hexGrid", json!("none"));
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(40.0), json!(40.0)));
        assert_eq!(panel.value("Extent H").as_deref(), Some("40 pt"));
        ok(&mut panel);
        assert_eq!(steps(&panel), undo);
    }

    /// With a hex grid on, the extent edited last sets the cell's size, and the other row shows the length that keeps
    /// the source's proportions.
    #[test]
    fn the_other_extent_follows_the_edited_one_in_a_hex_grid() {
        let mut panel = adjusting(json!({ "hexGrid": "auto" }));
        set(&mut panel, "extentW", json!(40.0));
        assert_eq!(option(&panel, "extentH"), json!(20.0));
        assert_eq!(panel.value("Extent H").as_deref(), Some("20 pt"));
        set(&mut panel, "extentH", json!(30.0));
        assert_eq!(option(&panel, "extentW"), json!(60.0));
        assert_eq!(panel.value("Extent W").as_deref(), Some("60 pt"));
        ok(&mut panel);
        assert_eq!((option(&panel, "extentW"), option(&panel, "extentH")), (json!(60.0), json!(30.0)));
    }

    /// Rotation changes the cell of a hex grid, so an extent's opening value can then be an edit.
    #[test]
    fn an_extent_set_back_to_its_opening_value_still_sizes_a_turned_hex_grid() {
        let mut panel = adjusting(json!({ "hexGrid": "auto" }));
        assert_eq!(option(&panel, "extentH"), json!(10.0));
        set(&mut panel, "angle", json!(90.0));
        let near = |panel: &Panel, key: &str, value: f64| (option(panel, key).as_f64().unwrap() - value).abs() < 1e-9;
        assert!(near(&panel, "extentW", 10.0) && near(&panel, "extentH", 20.0));
        set(&mut panel, "extentH", json!(10.0));
        assert!(near(&panel, "extentW", 5.0) && near(&panel, "extentH", 10.0));
        ok(&mut panel);
        assert!(near(&panel, "extentW", 5.0) && near(&panel, "extentH", 10.0));
    }

    #[test]
    fn copy_rotation_previews_and_applies_as_one_undo_step() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        set(&mut panel, "copyRotation", json!(30.0));
        assert_ne!(panel.app().session.active().unwrap().doc, before);
        assert_eq!(option(&panel, "copyRotation"), json!(30.0), "the preview sets the option");
        assert_eq!(option(&panel, "angle"), json!(0.0));
        ok(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(steps(&panel), undo + 1);
        assert_eq!(option(&panel, "copyRotation"), json!(30.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "copyRotation"), json!(0.0));
    }

    #[test]
    fn cancel_takes_the_grid_preview_back() {
        let mut panel = adjusting(json!({}));
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = steps(&panel);
        set(&mut panel, "spaceX", json!(40.0));
        assert_eq!(option(&panel, "spaceX"), json!(40.0));
        cancel(&mut panel);
        assert!(!is_open(&panel));
        assert_eq!(panel.app().session.active().unwrap().doc, before);
        assert_eq!(steps(&panel), undo);
    }

    #[test]
    fn cancel_keeps_a_command_run_during_the_preview() {
        let mut panel = adjusting(json!({}));
        let (undo, space) = (steps(&panel), option(&panel, "spaceX"));
        set(&mut panel, "spaceX", json!(40.0));
        panel.app().run("object.repeater.options", json!({ "shiftY": 25.0 })).unwrap();
        panel.frame();
        assert_eq!(option(&panel, "spaceX"), json!(40.0), "the preview runs again over the command's edit");
        cancel(&mut panel);
        assert_eq!(option(&panel, "spaceX"), space);
        assert_eq!(option(&panel, "shiftY"), json!(25.0));
        assert_eq!(steps(&panel), undo + 1);
    }

    /// Values with more places than the fields show stay as they are until they are edited.
    #[test]
    fn ok_without_an_edit_records_nothing() {
        let mut panel = adjusting(json!({ "extentW": 100.0 / 7.0, "spaceY": 10.0 / 3.0, "shiftX": 100.0 / 3.0, "flipRowsVertical": true }));
        let undo = steps(&panel);
        ok(&mut panel);
        assert!(!is_open(&panel));
        for (key, value) in [("extentW", 100.0 / 7.0), ("spaceY", 10.0 / 3.0), ("shiftX", 100.0 / 3.0)] {
            assert_eq!(option(&panel, key), json!(value), "{key}");
        }
        assert_eq!(option(&panel, "flipRowsVertical"), json!(true));
        assert_eq!(steps(&panel), undo);
    }

    /// OK sends the edited options alone, so it keeps what a command did to the others while the dialog was open.
    #[test]
    fn ok_keeps_an_option_a_command_changed_while_the_dialog_was_open() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({}));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(preview)));
            let shift = option(&panel, "shiftX");
            panel.app().run("object.repeater.options", json!({ "spaceX": 12.0 })).unwrap();
            panel.frame();
            set(&mut panel, "shiftX", json!(50.0));
            panel.app().run("object.repeater.options", json!({ "spaceY": 9.0 })).unwrap();
            panel.frame();
            ok(&mut panel);
            assert!(!is_open(&panel));
            assert_eq!(option(&panel, "shiftX"), json!(50.0), "preview {preview}");
            for undone in [false, true] {
                assert_eq!(option(&panel, "spaceX"), json!(12.0), "preview {preview}, undone {undone}");
                assert_eq!(option(&panel, "spaceY"), json!(9.0), "preview {preview}, undone {undone}");
                if !undone {
                    panel.app().run("edit.undo", json!({})).unwrap();
                    assert_eq!(option(&panel, "shiftX"), shift, "OK is a step of its own");
                }
            }
        }
    }

    #[test]
    fn an_extent_or_space_that_leaves_no_cell_keeps_the_dialog_open() {
        for preview in [false, true] {
            let mut panel = adjusting(json!({}));
            if !preview {
                panel.click("Preview");
                panel.frame();
            }
            assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(preview)));
            let before = panel.app().session.active().unwrap().doc.clone();
            let undo = steps(&panel);
            for (key, refused) in [("extentW", 0.0), ("extentH", -1.0), ("spaceX", -20.0), ("spaceY", -10.0)] {
                let start = option(&panel, key);
                set(&mut panel, key, json!(refused));
                assert_eq!(panel.app().session.active().unwrap().doc, before, "preview {preview}: {key} {refused} is not drawn");
                ok(&mut panel);
                let held = panel.app().dialogs().unwrap().with(|host| matches!(host.held_state(dialog_id(KEY)), Some(HeldOk::Refused(_))));
                assert!(held, "preview {preview}: {key} {refused} is refused");
                assert_eq!(panel.app().session.active().unwrap().doc, before);
                set(&mut panel, key, start);
            }
            assert_eq!(steps(&panel), undo);
            set(&mut panel, "extentW", json!(25.0));
            ok(&mut panel);
            assert!(!is_open(&panel));
            assert_eq!(option(&panel, "extentW"), json!(25.0));
        }
    }

    /// The rows show the stored values: distances in the General unit, and the flips as check boxes.
    #[test]
    fn the_grid_rows_show_the_options_in_the_general_unit() {
        let mut panel = adjusting(json!({ "spaceX": 72.0, "verticalFirst": true }));
        cancel(&mut panel);
        panel.app().run("prefs.set", json!({ "key": "unitsGeneral", "value": "Inches" })).unwrap();
        reopen(&mut panel);
        assert_eq!(panel.value("Space X").as_deref(), Some("1 in"));
        assert_eq!(panel.toggled("Vertical First"), Some(Mixed::Same(true)));
        panel.click("Flip Alternate Rows Horizontally");
        panel.frame();
        assert_eq!(option(&panel, "flipRowsHorizontal"), json!(true), "the click previews");
        panel.type_into("Space X", "2");
        panel.frame();
        assert_eq!(option(&panel, "spaceX"), json!(144.0));
    }
}
