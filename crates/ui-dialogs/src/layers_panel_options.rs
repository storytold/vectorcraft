//! Layers panel › Panel Options…: Show Layers Only, Locate Selected Objects, the row size and
//! which rows show thumbnails.
//!
//! Fields: `layersOnly`, `locateSelected`, `rowSize` (`small`, `medium`, `large` or `other`),
//! `otherSize` (the row height in points for `other`, 12 to 100, at least the theme's label height),
//! `thumbLayers`, `thumbGroups` and `thumbObjects`. OK applies them to the panel (kept with the UI state).

use craft::ui::contract::Bind;
use craft::ui::list::{ListRow, ThumbPoints, ThumbSize};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::UnitKind;
use craft::ui::style::StyleCx;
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
fn rows(minimum: u16) -> Vec<Param> {
    let sizes = [("small", tl!("Small")), ("medium", tl!("Medium")), ("large", tl!("Large")), ("other", tl!("Other"))];
    let sizes = sizes.into_iter().map(|(id, label)| (id.to_owned(), label.into())).collect();
    let (lo, hi) = (i64::from(minimum), i64::from(ThumbPoints::MAX));
    vec![
        Param::new("layersOnly", tl!("Show Layers Only"), ParamKind::bool(false)),
        Param::new("locateSelected", tl!("Locate Selected Objects"), ParamKind::bool(false)),
        Param::new("rowSize", tl!("Row Size:"), ParamKind::choice(sizes, Some("medium".to_owned()))),
        Param::new("otherSize", tl!("Other row height"), ParamKind::int(Some(lo), Some(hi), i64::from(OTHER_SIZE.max(minimum))))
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
    let ctx = app.ui_ctx().ok_or("no window")?;
    // Match the list's text minimum so the field never promises a shorter row than is drawn.
    let minimum = StyleCx::with_root(&ctx, |cx| ListRow::row_height(cx, ThumbSize::Custom(ThumbPoints::new(ThumbPoints::MIN)), false)).ceil() as u16;
    let minimum = ThumbPoints::new(minimum).get();
    let o = app.layers_panel();
    let mut fields = DialogFields::new();
    fields.set("layersOnly", o.layers_only);
    fields.set("locateSelected", o.locate_selected);
    fields.set("rowSize", SIZES.iter().find(|s| s.1 == o.row_size).map_or("medium", |s| s.0));
    fields.set("otherSize", i64::from(ThumbPoints::new(o.other_size).get().max(minimum)));
    fields.set("thumbLayers", o.thumb_layers);
    fields.set("thumbGroups", o.thumb_groups);
    fields.set("thumbObjects", o.thumb_objects);
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, move |fields| {
        ParamDialog::command(CMD, tl!("Layers Panel Options"), rows(minimum)).values(Bind::bound(fields))
    });
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let f = &result.fields;
        let flag = |key: &str| f.bool(key).unwrap_or_default();
        let PanelOptions { other_size, show_opacity, .. } = *app.layers_panel();
        *app.layers_panel_mut() = PanelOptions {
            layers_only: flag("layersOnly"),
            locate_selected: flag("locateSelected"),
            row_size: SIZES.iter().find(|s| Some(s.0) == f.text("rowSize")).map_or(RowSize::Medium, |s| s.1),
            other_size: f.int("otherSize").and_then(|v| u16::try_from(v).ok()).map_or(other_size, |v| ThumbPoints::new(v).get()),
            thumb_layers: flag("thumbLayers"),
            thumb_groups: flag("thumbGroups"),
            thumb_objects: flag("thumbObjects"),
            // The panel's menu turns it on and off.
            show_opacity,
        };
        Ok(())
    };
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {

    /// `CMD` of this module.
    pub const CMD: &str = super::CMD;
}
