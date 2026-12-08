//! Render Settings › Raster Settings…: the resolution, background and color model of the rendered
//! image of each selected object's 3D effect.
//!
//! Fields: `document` (Use Document Raster Effects Resolution), `resolution` (1 to 2400 ppi),
//! `background` (`transparent` or `white`) and `colorModel` (`document`, shown as RGB, the image it
//! makes in every document; `grayscale` or `bitmap`). A field the selected objects hold differently
//! opens blank, and OK leaves it as each object has it. OK runs one `effect.setParams` over the objects
//! selected when the dialog opened, one undo step, which records none when every object already
//! holds what it sets. While another document is the active one, or after the document was
//! reverted or had an Undo, Redo or canceled edit, OK keeps the dialog open with the reason.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Map, Value, json};
use vectorcraft_doc::Node;

use super::{find, rendered_warning_of, rendered_warnings, selected_renders, send_to, shared_render, takes_render};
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
    let opening = opening_resolution(&resolutions, ppi);
    match opening {
        Some(r) => fields.set("resolution", FieldValue::Number(r)),
        None => fields.set_mixed("resolution"),
    }
    let background = shared_render(&renders, "background").as_ref().and_then(Value::as_str).map(str::to_owned);
    match &background {
        Some(b) => fields.set("background", FieldValue::Text(b.clone())),
        None => fields.set_mixed("background"),
    }
    let color_model = shared_render(&renders, "colorModel").as_ref().and_then(Value::as_str).map(str::to_owned);
    match &color_model {
        Some(m) => fields.set("colorModel", FieldValue::Text(m.clone())),
        None => fields.set_mixed("colorModel"),
    }
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, |fields| dialog().values(Bind::bound(fields)));
    let (doc, targets) = app
        .session
        .active()
        .map(|st| {
            let targets = st
                .selection
                .objects
                .iter()
                .filter_map(|id| st.doc.node(*id))
                .filter(|n| find(n).is_some_and(|t| takes_render(&t.effect)))
                .cloned()
                .collect();
            (Some((st.uid, st.reverts, st.history_restores)), targets)
        })
        .unwrap_or_default();
    let opened = Opened { document, resolution: opening, background, color_model, doc, targets };
    open_held(app, dialog, move |app, answer| ok(app, answer, &opened)).ok_or("no window")?;
    Ok(())
}

fn opening_resolution(resolutions: &[Option<f64>], ppi: f64) -> Option<f64> {
    let mut effective = resolutions.iter().map(|r| r.unwrap_or(ppi));
    let Some(first) = effective.next() else {
        return Some(ppi);
    };
    effective.all(|r| r == first).then_some(first)
}

/// The dialog over its rows. Color's `document` shows as RGB in every document: the image is made in
/// RGB, and a CMYK document's PDF export converts it as it converts raster effect images.
fn dialog<'a>() -> ParamDialog<'a> {
    let backgrounds = vec![("transparent".to_owned(), tl!("Transparent").into()), ("white".to_owned(), tl!("White").into())];
    let models = vec![
        ("document".to_owned(), tl!("RGB").into()),
        ("grayscale".to_owned(), tl!("Grayscale").into()),
        ("bitmap".to_owned(), tl!("Bitmap").into()),
    ];
    let params = vec![
        Param::new("document", tl!("Use Document Raster Effects Resolution"), ParamKind::bool(true)),
        Param::number("resolution", tl!("Resolution (ppi):"), 72.0, 1.0, 0).bounds(Some(1.0), Some(2400.0)).enabled_when("document", false),
        Param::new("colorModel", tl!("Color:"), ParamKind::choice(models, None)),
        Param::new("background", tl!("Background:"), ParamKind::radio(backgrounds, None)),
    ];
    ParamDialog::new(KIND, tl!("Raster Settings"), params)
}

/// The values the dialog opened on; `None` for a field that opened blank.
#[derive(Clone, Debug)]
struct Opened {
    document: Option<bool>,
    resolution: Option<f64>,
    background: Option<String>,
    color_model: Option<String>,
    /// The document the dialog opened on: its uid, and its revert count and history restore count (Undo, Redo or a canceled edit) then.
    doc: Option<(u64, u64, u64)>,
    /// The selected objects whose render settings the dialog opened on, as they were then: OK sets
    /// these.
    targets: Vec<Node>,
}

/// The render settings the answer `f` sets, given the values the dialog opened on: a field left
/// blank or unchanged sets nothing, and a resolution sets only when it was changed or the
/// document's resolution was switched off.
fn edited(f: &DialogFields, opened: &Opened) -> Result<Map<String, Value>, String> {
    let mut render = Map::new();
    let resolution = f.number("resolution");
    match f.bool("document") {
        // Every object already uses the document's resolution.
        Some(true) if opened.document == Some(true) => {}
        Some(true) => {
            render.insert("resolution".into(), Value::Null);
        }
        // Every object already has its own resolution: a blank one leaves each as it is.
        // ... and an unchanged shared one is left as it is too.
        Some(false) if opened.document == Some(false) && (resolution.is_none() || resolution == opened.resolution) => {}
        Some(false) => {
            render.insert("resolution".into(), json!(resolution.ok_or(NO_RESOLUTION)?));
        }
        None => {
            if let Some(r) = resolution.filter(|r| Some(*r) != opened.resolution) {
                render.insert("resolution".into(), json!(r));
            }
        }
    }
    if let Some(background) = f.text("background").filter(|b| opened.background.as_deref() != Some(*b)) {
        render.insert("background".into(), json!(background));
    }
    if let Some(model) = f.text("colorModel").filter(|m| opened.color_model.as_deref() != Some(*m)) {
        render.insert("colorModel".into(), json!(model));
    }
    Ok(render)
}

/// OK: sets the edited render settings on the 3D effect of every object the dialog opened on, one
/// undo step. While another document is the active one, after that document was reverted or had an
/// Undo, Redo or canceled edit, once one of those objects was changed, deleted, locked or hidden, or while another
/// edit is in progress, OK keeps the dialog open with the reason.
fn ok(app: &mut VectorcraftApp, answer: &ParamResult, opened: &Opened) -> Result<(), String> {
    let render = edited(&answer.fields, opened)?;
    if render.is_empty() {
        return Ok(());
    }
    let Some((uid, reverts, restores)) = opened.doc else { return Ok(()) };
    let st = app
        .session
        .active()
        .filter(|st| st.uid == uid)
        .ok_or_else(|| tl!("Return to the original drawing to change its raster settings.").to_owned())?;
    if st.reverts != reverts {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
    }
    if st.history_restores != restores {
        return Err(tl!("Reopen Raster Settings after Undo, Redo or a canceled edit.").to_owned());
    }
    let stale = {
        let editable = st.doc.editable();
        opened.targets.is_empty() || opened.targets.iter().any(|t| st.doc.node(t.id) != Some(t) || !editable(t.id))
    };
    if stale {
        return Err(tl!("The objects were changed, deleted or locked. Reopen Raster Settings to continue.").to_owned());
    }
    // A pending tool edit would be applied before the change, after these checks.
    if app.session.tool_editing() {
        return Err(tl!("Finish the active edit first.").to_owned());
    }
    let ids: Vec<u64> = opened.targets.iter().map(|t| t.id.0).collect();
    let status = app.ui.status.clone();
    let shown = (!status.is_empty() && rendered_warnings(app, &ids).any(|w| w == status)).then_some(status);
    let mut changed = Map::new();
    changed.insert(vectorcraft_effects::RENDER.into(), Value::Object(render));
    send_to(app, changed, &ids)?;
    match rendered_warning_of(app, &ids) {
        Some(message) => app.ui.status = message,
        // The objects' earlier warning goes once they render, while the status line still shows it:
        // a selected object that still gives it keeps it, and otherwise the selection's first
        // warning, if any, takes its place.
        None if shown.is_some_and(|w| w == app.ui.status) => {
            let selection: Vec<u64> = app.session.active().map(|st| st.selection.objects.iter().map(|id| id.0).collect()).unwrap_or_default();
            let mut first = None;
            let kept = rendered_warnings(app, &selection).any(|w| {
                let same = w == app.ui.status;
                first.get_or_insert(w);
                same
            });
            if !kept {
                app.ui.status = first.unwrap_or_default();
            }
        }
        None => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_resolution_compares_document_and_explicit_ppi() {
        assert_eq!(opening_resolution(&[None, Some(150.0)], 72.0), None);
        assert_eq!(opening_resolution(&[Some(150.0), None], 72.0), None);
        assert_eq!(opening_resolution(&[None, Some(150.0)], 150.0), Some(150.0));
        assert_eq!(opening_resolution(&[None, None], 72.0), Some(72.0));
        assert_eq!(opening_resolution(&[], 72.0), Some(72.0));
        assert_eq!(opening_resolution(&[Some(72.0), Some(150.0)], 72.0), None);
    }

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
        let on = Opened { document: Some(true), resolution: Some(72.0), background: Some("transparent".into()), ..opened() };
        assert_eq!(edited(&fields(&[("document", FieldValue::Bool(false))]), &on), Err(NO_RESOLUTION.to_string()));
        let own = Opened { document: Some(false), resolution: None, background: Some("transparent".into()), ..opened() };
        let kept = edited(&fields(&[("document", FieldValue::Bool(false)), ("background", FieldValue::Text("white".into()))]), &own).unwrap();
        assert_eq!(kept, Map::from_iter([("background".to_string(), json!("white"))]));
        let mixed = Opened { document: None, resolution: Some(150.0), ..opened() };
        assert_eq!(edited(&fields(&[("resolution", FieldValue::Number(150.0))]), &mixed), Ok(Map::new()));
        let changed = edited(&fields(&[("resolution", FieldValue::Number(200.0))]), &mixed).unwrap();
        assert_eq!(changed.get("resolution").and_then(Value::as_f64), Some(200.0));
    }

    /// OK on the values the dialog opened on sets nothing: the document's resolution that every
    /// object already uses and the background they already share are left out. A switch to the
    /// document's resolution or a new background still sets them, and a background picked over a
    /// mixed one sets it.
    #[test]
    fn ok_on_unchanged_values_sets_nothing() {
        let on = Opened {
            document: Some(true),
            resolution: Some(72.0),
            background: Some("transparent".into()),
            color_model: Some("document".into()),
            ..opened()
        };
        let unchanged = fields(&[
            ("document", FieldValue::Bool(true)),
            ("resolution", FieldValue::Number(72.0)),
            ("background", FieldValue::Text("transparent".into())),
            ("colorModel", FieldValue::Text("document".into())),
        ]);
        assert_eq!(edited(&unchanged, &on), Ok(Map::new()));
        let own = Opened { document: Some(false), resolution: Some(150.0), background: Some("transparent".into()), ..opened() };
        let kept = fields(&[("document", FieldValue::Bool(false)), ("resolution", FieldValue::Number(150.0))]);
        assert_eq!(edited(&kept, &own), Ok(Map::new()));
        let raised = edited(&fields(&[("document", FieldValue::Bool(false)), ("resolution", FieldValue::Number(200.0))]), &own).unwrap();
        assert_eq!(raised, Map::from_iter([("resolution".to_string(), json!(200.0))]));
        let switched = edited(&fields(&[("document", FieldValue::Bool(true))]), &own).unwrap();
        assert_eq!(switched, Map::from_iter([("resolution".to_string(), Value::Null)]));
        let white = edited(&fields(&[("background", FieldValue::Text("white".into()))]), &on).unwrap();
        assert_eq!(white, Map::from_iter([("background".to_string(), json!("white"))]));
        let mixed = Opened { document: Some(true), resolution: Some(72.0), ..opened() };
        let picked = edited(&fields(&[("background", FieldValue::Text("transparent".into()))]), &mixed).unwrap();
        assert_eq!(picked, Map::from_iter([("background".to_string(), json!("transparent"))]));
        let gray = edited(&fields(&[("colorModel", FieldValue::Text("grayscale".into()))]), &on).unwrap();
        assert_eq!(gray, Map::from_iter([("colorModel".to_string(), json!("grayscale"))]));
        let model = edited(&fields(&[("colorModel", FieldValue::Text("document".into()))]), &mixed).unwrap();
        assert_eq!(model, Map::from_iter([("colorModel".to_string(), json!("document"))]), "a model picked over a mixed one sets it");
    }

    /// The values a dialog opened blank on, with no document or objects.
    fn opened() -> Opened {
        Opened { document: None, resolution: None, background: None, color_model: None, doc: None, targets: vec![] }
    }
}
