//! Layers panel › Panel Options…: Show Layers Only, Locate Selected Objects, the row size and
//! which rows show thumbnails.
//!
//! Fields: `layersOnly`, `locateSelected`, `rowSize` (`small`, `medium`, `large` or `other`),
//! `otherSize` (the row height in points for `other`, 12 to 100), `thumbLayers`, `thumbGroups` and
//! `thumbObjects`. OK applies them to the panel (kept with the UI state).

use craft::ui::contract::Bind;
use craft::ui::list::ThumbPoints;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::UnitKind;
use serde_json::Value;

use super::host::open_held;
use crate::VectorcraftApp;
use crate::panels::layers::{OTHER_SIZE, PanelOptions, RowSize};

/// The command Layers Panel Options answers for; the key of its dialog.
const CMD: &str = "ui.layersPanelOptions";

/// The row sizes the dialog offers: the field's value and the size it stands for.
const SIZES: [(&str, RowSize); 4] = [("small", RowSize::Small), ("medium", RowSize::Medium), ("large", RowSize::Large), ("other", RowSize::Other)];

/// The dialog's rows.
// PLAN: the sheet names `Param::bool`/`Param::choice`; the framework has `Param::new(key, label, ParamKind::..)` only.
fn rows() -> Vec<Param> {
    let sizes = [("small", tl!("Small")), ("medium", tl!("Medium")), ("large", tl!("Large")), ("other", tl!("Other"))];
    let sizes = sizes.into_iter().map(|(id, label)| (id.to_owned(), label.into())).collect();
    let (lo, hi) = (i64::from(ThumbPoints::MIN), i64::from(ThumbPoints::MAX));
    vec![
        Param::new("layersOnly", tl!("Show Layers Only"), ParamKind::bool(false)),
        Param::new("locateSelected", tl!("Locate Selected Objects"), ParamKind::bool(false)),
        Param::new("rowSize", tl!("Row Size:"), ParamKind::choice(sizes, Some("medium".to_owned()))),
        Param::new("otherSize", tl!("Other row height"), ParamKind::int(Some(lo), Some(hi), i64::from(OTHER_SIZE)))
            .unit(UnitKind::Points)
            .enabled_when("rowSize", "other"),
        Param::section(tl!("Thumbnails:")),
        Param::new("thumbLayers", tl!("Layers"), ParamKind::bool(true)),
        Param::new("thumbGroups", tl!("Group"), ParamKind::bool(true)),
        Param::new("thumbObjects", tl!("Object"), ParamKind::bool(true)),
    ]
}

/// `ui.layersPanelOptions`: open the dialog on the panel's options.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let o = &app.ui.layers_panel;
    let mut fields = DialogFields::new();
    fields.set("layersOnly", o.layers_only);
    fields.set("locateSelected", o.locate_selected);
    fields.set("rowSize", SIZES.iter().find(|s| s.1 == o.row_size).map_or("medium", |s| s.0));
    fields.set("otherSize", i64::from(ThumbPoints::new(o.other_size).get()));
    fields.set("thumbLayers", o.thumb_layers);
    fields.set("thumbGroups", o.thumb_groups);
    fields.set("thumbObjects", o.thumb_objects);
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, |fields| {
        ParamDialog::command(CMD, tl!("Layers Panel Options"), rows()).values(Bind::bound(fields))
    });
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let f = &result.fields;
        let flag = |key: &str| f.bool(key).unwrap_or_default();
        let other_size = app.ui.layers_panel.other_size;
        app.ui.layers_panel = PanelOptions {
            layers_only: flag("layersOnly"),
            locate_selected: flag("locateSelected"),
            row_size: SIZES.iter().find(|s| Some(s.0) == f.text("rowSize")).map_or(RowSize::Medium, |s| s.1),
            other_size: f.int("otherSize").and_then(|v| u16::try_from(v).ok()).map_or(other_size, |v| ThumbPoints::new(v).get()),
            thumb_layers: flag("thumbLayers"),
            thumb_groups: flag("thumbGroups"),
            thumb_objects: flag("thumbObjects"),
        };
        Ok(())
    };
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vectorcraft_engine::Session;

    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app
    }

    /// The open dialog's id and fields.
    fn open_dialog(app: &VectorcraftApp) -> (craft::ui::dialog::DialogId, Value) {
        let open = app.dialogs().unwrap().with(|host| host.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(CMD))).unwrap();
        (open.id, open.fields.unwrap())
    }

    /// Sets `edits` in the open dialog, presses OK and runs the host pump, which runs the held OK.
    fn apply(app: &mut VectorcraftApp, edits: &[(&str, Value)]) {
        let ctx = app.ui_ctx.clone().unwrap();
        let (id, _) = open_dialog(app);
        let dialogs = app.dialogs().unwrap();
        for (field, value) in edits {
            dialogs.with(|host| host.set_json_field(&ctx, id, field, value.clone())).unwrap();
        }
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(app, &ctx);
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
    }

    #[test]
    fn panel_options_round_trip_and_apply() {
        let mut app = app();
        app.run("ui.layersPanelOptions", json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["rowSize"], json!("medium"));
        apply(&mut app, &[("layersOnly", json!(true)), ("rowSize", json!("large")), ("thumbObjects", json!(false))]);
        let o = &app.ui.layers_panel;
        assert!(o.layers_only && !o.thumb_objects && o.thumb_layers);
        assert_eq!(o.row_size, RowSize::Large);
        app.run("ui.layersPanelOptions", json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["rowSize"], json!("large"), "opens on the saved size");
        // Options saved with a row height in points load as the nearest size.
        let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": 500}})).unwrap();
        assert_eq!(old.layers_panel.row_size, RowSize::Large);
    }

    /// Row Size › Other draws the rows at the height `otherSize` gives (12 to 100 pt), keeps it with the
    /// UI state, and opens the dialog on it again; a height outside that range is refused.
    #[test]
    fn other_row_size_sets_the_row_height_in_points() {
        let mut app = app();
        app.run(CMD, json!({})).unwrap();
        let (id, fields) = open_dialog(&app);
        assert_eq!(fields["otherSize"], json!(OTHER_SIZE), "opens on the default height");
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(&ctx, id, "rowSize", json!("other"))).unwrap();
        for bad in [json!(11), json!(101), json!(500)] {
            assert!(dialogs.with(|host| host.set_json_field(&ctx, id, "otherSize", bad.clone())).is_err(), "{bad} is refused");
        }
        apply(&mut app, &[("rowSize", json!("other")), ("otherSize", json!(50))]);
        let o = &app.ui.layers_panel;
        assert_eq!((o.row_size, o.other_size), (RowSize::Other, 50));
        assert_eq!(o.thumb_size(), craft::ui::list::ThumbSize::Custom(ThumbPoints::new(50)));
        let back: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert_eq!((back.layers_panel.row_size, back.layers_panel.other_size), (RowSize::Other, 50), "kept with the UI state");
        app.run(CMD, json!({})).unwrap();
        let fields = open_dialog(&app).1;
        assert_eq!((&fields["rowSize"], &fields["otherSize"]), (&json!("other"), &json!(50)), "opens on the saved size");
        // A saved height outside the range is drawn, and shown, at the nearest end of it.
        let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": "other", "otherSize": 500}})).unwrap();
        assert_eq!(old.layers_panel.thumb_size(), craft::ui::list::ThumbSize::Custom(ThumbPoints::new(100)));
        // One that is not a height in points loads as the default, and the other options still load.
        for (saved, loaded) in [(json!(50.4), 50), (json!(-5), 12), (json!(1e9), 100), (json!("tall"), OTHER_SIZE)] {
            let state = json!({"layers_panel": {"rowSize": "other", "otherSize": saved, "layersOnly": true}});
            let old: crate::UiState = serde_json::from_value(state).unwrap();
            assert_eq!((old.layers_panel.other_size, old.layers_panel.layers_only), (loaded, true), "{saved}");
        }
        let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": "other"}})).unwrap();
        assert_eq!(old.layers_panel.other_size, OTHER_SIZE, "options saved without a height");
    }

    /// Locate Selected Objects is off by default and in options saved without it; OK turns it on
    /// and keeps it with the UI state, and the dialog opens on it again.
    #[test]
    fn locate_selected_objects_is_off_by_default_and_kept_with_the_ui_state() {
        let mut app = app();
        app.run("ui.layersPanelOptions", json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["locateSelected"], json!(false));
        apply(&mut app, &[("locateSelected", json!(true))]);
        let back: crate::UiState = serde_json::from_value(serde_json::to_value(&app.ui).unwrap()).unwrap();
        assert!(back.layers_panel.locate_selected, "kept with the UI state");
        app.run("ui.layersPanelOptions", json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["locateSelected"], json!(true));
        let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"layersOnly": true}})).unwrap();
        assert!(old.layers_panel.layers_only && !old.layers_panel.locate_selected, "options saved without it");
    }

    /// `ui.layersPanelOptions` opens the dialog whose `key` its params text names, as `ui.inspect` lists it.
    #[test]
    fn panel_options_params_text_names_the_dialog_key_ui_inspect_lists() {
        let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == CMD).expect("registered").3;
        let mut app = app();
        app.run(CMD, json!({})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let ui = crate::control::inspect(&app, &ctx);
        let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
        assert_eq!(key, CMD);
        assert!(doc.contains(&format!("dialog `{key}`")), "{CMD} opens `{key}`, which its params text does not name");
    }
}
