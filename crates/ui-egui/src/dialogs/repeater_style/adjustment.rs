//! Preview geometry adjustments on the drawing that opened Repeater Style.

use std::sync::{Arc, Mutex, PoisonError};

use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::UnitKind;
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value, json};
use vectorcraft_doc::NodeId;

use crate::VectorcraftApp;
use crate::dialogs::form::fields_of;
use crate::dialogs::host::{HeldOptions, PreviewsOn, open_held_with, preview_canvas};
use crate::dialogs::preview::LivePreview;

pub(super) const OPEN: &str = "ui.repeaterAdjustment";
const KEY: &str = "repeaterAdjustment";
const COMMAND: &str = "object.repeater.options";

pub(super) type Preview = Arc<Mutex<LivePreview>>;

pub(super) fn open(app: &mut VectorcraftApp, drawing: (u64, u64), node: NodeId, parent: DialogId) -> Result<Preview, String> {
    let ctx = app.ui_ctx.clone().ok_or_else(|| tl!("No window is open.").to_owned())?;
    let info = app.session.execute("object.repeater.info", &json!({ "ids": [node.0] })).map_err(|error| error.to_string())?;
    let row = info["repeaters"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == node.0))
        .and_then(Value::as_object)
        .ok_or_else(|| tl!("Select a Repeater.").to_owned())?;
    let fields = fields(row);
    let initial = fields_of(&fields, row);
    let canvas = preview_canvas(app);
    let dialog = HostedParamDialog::new(&ctx, KEY, initial, move |values| {
        ParamDialog::new(KEY, tl!("Repeater Adjustment"), fields.clone()).previews_on(true, canvas).values(Bind::bound(values))
    });
    let shared = Arc::new(Mutex::new(LivePreview::default()));
    let (apply, close) = (shared.clone(), shared.clone());
    let commit = move |app: &mut VectorcraftApp, result: &ParamResult| {
        if !app.session.active().is_some_and(|doc| (doc.uid, doc.reverts) == drawing) {
            return Err(tl!("Return to the original drawing to apply the adjustment.").to_owned());
        }
        let params = params_for(node, &result.fields);
        let preview = std::mem::take(&mut *apply.lock().unwrap_or_else(PoisonError::into_inner));
        preview.commit(app, COMMAND, params).map(|_| ())
    };
    let cancel = Box::new(move |app: &mut VectorcraftApp| {
        let preview = std::mem::take(&mut *close.lock().unwrap_or_else(PoisonError::into_inner));
        preview.cancel(app);
    });
    open_held_with(app, dialog, commit, HeldOptions { parent: Some(parent), cancel: Some(cancel) })
        .ok_or_else(|| tl!("No window is open.").to_owned())?;
    Ok(shared)
}

fn fields(values: &Map<String, Value>) -> Vec<Param> {
    let modes = || vec![("none".to_owned(), tl!("None").into()), ("backdropContent".to_owned(), tl!("Backdrop Content").into())];
    let mut fields: Vec<_> = [("scaling", tl!("Scaling")), ("colorizer", tl!("Colorizer"))]
        .into_iter()
        .filter_map(|(key, label)| {
            let mode = values.get(key)?.as_str()?;
            Some(Param::new(key, label, ParamKind::choice(modes(), Some(mode.to_owned()))))
        })
        .collect();
    if let Some(on) = values.get("rotateByTone").and_then(Value::as_bool) {
        fields.push(Param::new("rotateByTone", tl!("Rotate by Tone"), ParamKind::bool(on)));
    }
    // Only the Grid layout sizes its copies by Content.
    let grid = values.get("geometry").and_then(Value::as_str) == Some("grid");
    fields.extend(
        [
            ("content", tl!("Content"), 0.0, 1000.0, UnitKind::Percent),
            ("angle", tl!("Rotation"), -360.0, 360.0, UnitKind::Degrees),
            ("scaleMin", tl!("Minimum Scale"), 0.0, 1000.0, UnitKind::Percent),
            ("scaleMax", tl!("Maximum Scale"), 0.0, 1000.0, UnitKind::Percent),
            ("toneRotation", tl!("Rotation by Tone"), -360.0, 360.0, UnitKind::Degrees),
        ]
        .into_iter()
        .filter(|(key, ..)| grid || *key != "content")
        .filter_map(|(key, label, lo, hi, unit)| {
            let value = values.get(key)?.as_f64()?;
            Some(Param::new(key, label, ParamKind::range(lo, hi, value, SliderScale::Linear)).unit(unit))
        }),
    );
    fields
}

fn params_for(node: NodeId, fields: &DialogFields) -> Value {
    let mut values = Map::new();
    for key in ["content", "angle", "scaleMin", "scaleMax", "toneRotation"] {
        if let Some(value) = fields.number(key) {
            values.insert(key.to_owned(), json!(value));
        }
    }
    for key in ["scaling", "colorizer"] {
        if let Some(value) = fields.text(key) {
            values.insert(key.to_owned(), json!(value));
        }
    }
    if let Some(value) = fields.bool("rotateByTone") {
        values.insert("rotateByTone".to_owned(), json!(value));
    }
    values.insert("ids".to_owned(), json!([node.0]));
    Value::Object(values)
}

pub(super) fn pump(app: &mut VectorcraftApp, node: NodeId, preview: Preview) {
    let settings = app.dialogs().and_then(|host| {
        host.with(|host| {
            host.get_by_id::<HostedParamDialog>(dialog_id(KEY)).map(|dialog| (dialog.is_previewing(), params_for(node, dialog.fields())))
        })
    });
    if let Some((on, params)) = settings {
        let mut live = std::mem::take(&mut *preview.lock().unwrap_or_else(PoisonError::into_inner));
        let _ = live.run(app, on, "Repeater Adjustment", COMMAND, &params);
        *preview.lock().unwrap_or_else(PoisonError::into_inner) = live;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_offered_only_for_the_grid_layout() {
        for (geometry, offered) in [("grid", true), ("alongPath", false), ("sunflower", false), ("recursion", false)] {
            let row = json!({ "geometry": geometry, "content": 100.0, "angle": 0.0 });
            let keys: Vec<String> = fields(row.as_object().unwrap()).into_iter().map(|p| p.key).collect();
            assert_eq!(keys.iter().any(|key| key == "content"), offered, "{geometry}: {keys:?}");
            assert!(keys.iter().any(|key| key == "angle"), "{geometry}: {keys:?}");
        }
    }
}
