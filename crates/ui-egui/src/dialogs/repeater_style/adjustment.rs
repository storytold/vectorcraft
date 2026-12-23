//! Preview geometry adjustments on the drawing that opened Repeater Style.

use std::sync::{Arc, Mutex, PoisonError};

use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::dialogs::form::{fields_of, json_of, label};
use crate::dialogs::host::{HeldOptions, PreviewsOn, open_held_with, preview_canvas};
use crate::dialogs::preview::LivePreview;
use crate::panels::repeater::FLIPS;

pub(super) const OPEN: &str = "ui.repeaterAdjustment";
const KEY: &str = "repeaterAdjustment";
const COMMAND: &str = "object.repeater.options";

/// The open dialog's live preview, with the values its fields opened with.
#[derive(Clone)]
pub(super) struct Preview {
    opened: Arc<Map<String, Value>>,
    live: Arc<Mutex<LivePreview>>,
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
    let preview = Preview { opened, live: Arc::default() };
    let (apply, close) = (preview.clone(), preview.live.clone());
    let commit = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !app.session.active().is_some_and(|doc| (doc.uid, doc.reverts) == drawing) {
            return Err(tl!("Return to the original drawing to apply the adjustment.").to_owned());
        }
        let params = params_for(node, &apply.opened, &result.fields);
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
    for [(x, x_label), (y, y_label)] in
        [[("extentW", tl!("Extent W:")), ("extentH", tl!("Extent H:"))], [("spaceX", tl!("Space X:")), ("spaceY", tl!("Space Y:"))]]
    {
        fields.extend(number(x, x_label).map(|row| row.length(lengths).beside_next()));
        fields.extend(number(y, y_label).map(|row| row.length(lengths)));
    }
    let shift = |key, text| number(key, text).map(|row| row.bounds(Some(-1000.0), Some(1000.0)).unit(UnitKind::Percent));
    fields.extend(shift("shiftX", tl!("Shift X:")).map(Param::beside_next));
    fields.extend(shift("shiftY", tl!("Shift Y:")));
    fields.extend(slider(values, "content", tl!("Content"), 0.0, 1000.0, UnitKind::Percent));
    fields.extend(switch(values, "fixedTileCount", tl!("Fixed Tile Count")));
    fields.extend(switch(values, "verticalFirst", tl!("Vertical First")));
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

/// The params that give the Repeater `node` the dialog's values that differ from the `opened` ones. An option at its
/// opening value stays out, so an edit a command makes to it while the dialog is open is kept.
fn params_for(node: NodeId, opened: &Map<String, Value>, fields: &DialogFields) -> Value {
    let mut params = json_of(&[], fields);
    params.retain(|key, value| opened.get(key) != Some(value));
    params.insert("ids".to_owned(), json!([node.0]));
    Value::Object(params)
}

pub(super) fn pump(app: &mut VectorcraftApp, node: NodeId, preview: Preview) {
    let settings = app.dialogs().and_then(|host| {
        host.with(|host| {
            host.get_by_id::<HostedParamDialog>(dialog_id(KEY))
                .map(|dialog| (dialog.is_previewing(), params_for(node, &preview.opened, dialog.fields())))
        })
    });
    if let Some((on, params)) = settings {
        let mut live = std::mem::take(&mut *preview.live.lock().unwrap_or_else(PoisonError::into_inner));
        let _ = live.run(app, on, "Repeater Adjustment", COMMAND, &params);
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
            "fixedTileCount": false, "verticalFirst": false, "flipRowsHorizontal": false, "flipRowsVertical": false,
            "flipColumnsHorizontal": false, "flipColumnsVertical": false, "angle": 0.0,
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
