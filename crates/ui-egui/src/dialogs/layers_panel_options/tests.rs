use super::*;
use crate::VectorcraftApp;
use crate::panels::layers::{OTHER_SIZE, RowSize};
use craft::ui::list::ThumbPoints;
use serde_json::Value;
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
    app.ui.layers_panel.show_opacity = true;
    app.run("ui.layersPanelOptions", json!({})).unwrap();
    assert_eq!(open_dialog(&app).1["rowSize"], json!("medium"));
    apply(&mut app, &[("layersOnly", json!(true)), ("rowSize", json!("large")), ("thumbObjects", json!(false))]);
    let o = &app.ui.layers_panel;
    assert!(o.layers_only && !o.thumb_objects && o.thumb_layers);
    assert_eq!(o.row_size, RowSize::Large);
    assert!(o.show_opacity, "OK keeps the panel menu's Show Opacity");
    app.run("ui.layersPanelOptions", json!({})).unwrap();
    assert_eq!(open_dialog(&app).1["rowSize"], json!("large"), "opens on the saved size");
    // Options saved with a row height in points load as the nearest size.
    let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": 500}})).unwrap();
    assert_eq!(old.layers_panel.row_size, RowSize::Large);
}

/// Row Size › Other uses `otherSize` (12 to 100 pt, at least the label height), keeps it with the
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
    // A saved height above the range is drawn, and shown, at the upper end of it.
    let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": "other", "otherSize": 500}})).unwrap();
    assert_eq!(old.layers_panel.thumb_size(), craft::ui::list::ThumbSize::Custom(ThumbPoints::new(100)));
    // Saved numbers are rounded and clamped; other values use the default without losing other options.
    for (saved, loaded) in [(json!(50.4), 50), (json!(-5), 12), (json!(1e9), 100), (json!("tall"), OTHER_SIZE)] {
        let state = json!({"layers_panel": {"rowSize": "other", "otherSize": saved, "layersOnly": true}});
        let old: crate::UiState = serde_json::from_value(state).unwrap();
        assert_eq!((old.layers_panel.other_size, old.layers_panel.layers_only), (loaded, true), "{saved}");
    }
    let old: crate::UiState = serde_json::from_value(json!({"layers_panel": {"rowSize": "other"}})).unwrap();
    assert_eq!(old.layers_panel.other_size, OTHER_SIZE, "options saved without a height");
}

/// Saved small heights reopen at the theme's label minimum; validation keeps the value honest.
#[test]
fn other_row_size_respects_the_label_minimum() {
    use craft::ui::list::ListRow;
    use craft::ui::runtime::frame::{FrameInput, set_input};
    use craft::ui::style::StyleCx;

    for scale in [1.0, 1.5, 2.0] {
        let mut app = app();
        let ctx = app.ui_ctx.clone().unwrap();
        let prefs = vectorcraft_engine::Prefs { ui_scaling: scale, ..Default::default() };
        set_input(&ctx, FrameInput::new(crate::app::root_env(&prefs, 1.0, None)));
        // Apply the pending root before measuring; without a frame, root styles use fallback tokens.
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(ctx.pixels_per_point(), scale as f32, "fixture applies the requested interface scale");
        let height = |size| StyleCx::with_root(&ctx, |cx| ListRow::row_height(cx, size, false));
        let minimum = height(craft::ui::list::ThumbSize::Custom(ThumbPoints::new(12))).ceil() as u16;
        assert!(minimum > 12 && minimum < 50, "fixture exercises a label minimum below a larger custom height");
        app.ui.layers_panel.row_size = RowSize::Other;
        app.ui.layers_panel.other_size = 12;
        app.run(CMD, json!({})).unwrap();
        let (id, fields) = open_dialog(&app);
        assert_eq!(fields["otherSize"], json!(minimum), "saved short height opens at the effective minimum");
        let dialogs = app.dialogs().unwrap();
        for bad in [json!(12), json!(minimum - 1), json!(101), json!("tall")] {
            assert!(dialogs.with(|host| host.set_json_field(&ctx, id, "otherSize", bad.clone())).is_err(), "{bad} is refused");
        }
        assert_eq!(open_dialog(&app).1["otherSize"], json!(minimum), "failed edits keep the accepted height");
        apply(&mut app, &[("otherSize", json!(minimum))]);
        assert_eq!(height(app.ui.layers_panel.thumb_size()), f32::from(app.ui.layers_panel.other_size));
        app.run(CMD, json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["otherSize"], json!(minimum));
        apply(&mut app, &[("otherSize", json!(50))]);
        assert_eq!(height(app.ui.layers_panel.thumb_size()), 50.0, "larger height is unchanged");
        app.run(CMD, json!({})).unwrap();
        assert_eq!(open_dialog(&app).1["otherSize"], json!(50));
    }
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
