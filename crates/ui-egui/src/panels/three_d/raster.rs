//! Render Settings › Raster Settings…: the resolution and background of the rendered image of each
//! selected object's 3D effect.
//!
//! Fields: `document` (Use Document Raster Effects Resolution), `resolution` (1 to 2400 ppi) and
//! `background` (`transparent` or `white`). A field the selected objects hold differently opens
//! blank, and OK leaves it as each object has it. OK runs one `effect.setParams` over the
//! selection, one undo step, which records none when every object already holds what it sets.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Map, Value, json};

use super::{Live, finish, selected_renders, send, shared_render, show_rendered_warning};
use crate::VectorcraftApp;
use crate::dialogs::host::open_held;

/// The dialog's key.
pub(crate) const KIND: &str = "threeDRasterSettings";

/// The message OK shows when Use Document Raster Effects Resolution is off and no resolution is
/// given.
const NO_RESOLUTION: &str = "Type a resolution from 1 to 2400 ppi";

/// Opens Raster Settings on the selected objects' render settings.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let renders = selected_renders(app);
    if renders.is_empty() {
        return Err("select an object with a 3D effect".into());
    }
    let ppi = app.session.active().map_or(72.0, |st| st.doc.raster_ppi());
    let resolutions: Vec<Option<f64>> = renders.iter().map(|r| r.get("resolution").and_then(Value::as_f64)).collect();
    let mut fields = DialogFields::new();
    let document = if resolutions.iter().all(Option::is_none) {
        Some(true)
    } else if resolutions.iter().all(Option::is_some) {
        Some(false)
    } else {
        None
    };
    match document {
        Some(d) => fields.set("document", FieldValue::Bool(d)),
        None => fields.set_mixed("document"),
    }
    let mut given = resolutions.iter().flatten();
    let opening = match given.next() {
        None => Some(ppi),
        Some(first) if given.all(|r| r == first) => Some(*first),
        Some(_) => None,
    };
    match opening {
        Some(r) => fields.set("resolution", FieldValue::Number(r)),
        None => fields.set_mixed("resolution"),
    }
    match shared_render(&renders, "background").as_ref().and_then(Value::as_str) {
        Some(b) => fields.set("background", FieldValue::Text(b.into())),
        None => fields.set_mixed("background"),
    }
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, |fields| dialog().values(Bind::bound(fields)));
    let opened = Opened { document, resolution: opening };
    open_held(app, dialog, move |app, answer| ok(app, answer, opened)).ok_or("no window")?;
    Ok(())
}

/// The dialog over its rows.
fn dialog<'a>() -> ParamDialog<'a> {
    let backgrounds = vec![("transparent".to_owned(), tl!("Transparent").into()), ("white".to_owned(), tl!("White").into())];
    let params = vec![
        Param::new("document", tl!("Use Document Raster Effects Resolution"), ParamKind::bool(true)),
        Param::number("resolution", tl!("Resolution (ppi):"), 72.0, 1.0, 0).bounds(Some(1.0), Some(2400.0)).enabled_when("document", false),
        Param::new("background", tl!("Background:"), ParamKind::radio(backgrounds, None)),
    ];
    ParamDialog::new(KIND, tl!("Raster Settings"), params)
}

/// The values the dialog opened on; `None` for a field that opened blank.
#[derive(Clone, Copy, Debug)]
struct Opened {
    document: Option<bool>,
    resolution: Option<f64>,
}

/// The render settings the answer `f` sets, given the values the dialog opened on: a field left
/// blank sets nothing, and a resolution sets only when it was changed or the document's resolution
/// was switched off.
fn edited(f: &DialogFields, opened: Opened) -> Result<Map<String, Value>, String> {
    let mut render = Map::new();
    let resolution = f.number("resolution");
    match f.bool("document") {
        Some(true) => {
            render.insert("resolution".into(), Value::Null);
        }
        // Every object already has its own resolution: a blank one leaves each as it is.
        Some(false) if opened.document == Some(false) && resolution.is_none() => {}
        Some(false) => {
            render.insert("resolution".into(), json!(resolution.ok_or(NO_RESOLUTION)?));
        }
        None => {
            if let Some(r) = resolution.filter(|r| Some(*r) != opened.resolution) {
                render.insert("resolution".into(), json!(r));
            }
        }
    }
    if let Some(background) = f.text("background") {
        render.insert("background".into(), json!(background));
    }
    Ok(render)
}

/// OK: sets the edited render settings on every selected object's 3D effect, one undo step.
fn ok(app: &mut VectorcraftApp, answer: &ParamResult, opened: Opened) -> Result<(), String> {
    let render = edited(&answer.fields, opened)?;
    if render.is_empty() {
        return Ok(());
    }
    finish(app);
    let mut changed = Map::new();
    changed.insert(vectorcraft_effects::RENDER.into(), Value::Object(render));
    send(app, changed, Live::Released);
    show_rendered_warning(app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(set: &[(&str, FieldValue)]) -> DialogFields {
        let mut f = DialogFields::new();
        for (key, value) in set {
            f.set(*key, value.clone());
        }
        f
    }

    /// With the document's resolution switched off and no resolution given, OK keeps the dialog
    /// open with the reason; when every object already had its own resolutions, which differ, a
    /// blank resolution keeps them and Background alone is set. With the switch blank, an unchanged
    /// resolution sets nothing and a changed one sets it.
    #[test]
    fn ok_needs_a_resolution_and_keeps_blank_fields() {
        let on = Opened { document: Some(true), resolution: Some(72.0) };
        assert_eq!(edited(&fields(&[("document", FieldValue::Bool(false))]), on), Err(NO_RESOLUTION.to_string()));
        let own = Opened { document: Some(false), resolution: None };
        let kept = edited(&fields(&[("document", FieldValue::Bool(false)), ("background", FieldValue::Text("white".into()))]), own).unwrap();
        assert_eq!(kept, Map::from_iter([("background".to_string(), json!("white"))]));
        let mixed = Opened { document: None, resolution: Some(150.0) };
        assert_eq!(edited(&fields(&[("resolution", FieldValue::Number(150.0))]), mixed), Ok(Map::new()));
        let changed = edited(&fields(&[("resolution", FieldValue::Number(200.0))]), mixed).unwrap();
        assert_eq!(changed.get("resolution").and_then(Value::as_f64), Some(200.0));
    }
}
