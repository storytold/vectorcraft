//! New Brush (the Brushes panel's New Brush button, its menu's New Brush…, and art dropped on the
//! panel): the type of brush to make. Scatter, Art and Pattern are off when no art is selected or
//! dropped. OK opens that type's Brush Options for the new brush
//! ([`super::brush_options::open_new`]), whose OK makes it; Cancel makes nothing.
//!
//! Fields: `type` (`calligraphic` | `scatter` | `art` | `bristle` | `pattern`) and `__art` (art is
//! selected or was dropped). The ids of the dropped art (without them, the selection's) stay with
//! the dialog's OK.

use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::display::Picture;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::Label;
use serde_json::Value;

use super::{brush_options, host};
use crate::VectorcraftApp;

/// The dialog key of New Brush.
pub const KIND: &str = "newBrush";

/// The brush types, in the Brushes panel's order.
const TYPES: [&str; 5] = ["calligraphic", "scatter", "art", "bristle", "pattern"];

/// Open New Brush for the art of `ids` (art dropped on the Brushes panel), else for the selection.
/// It starts on Art when there is art, and it starts on Calligraphic otherwise.
pub fn open(app: &mut VectorcraftApp, ids: Option<Value>) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document open")?;
    let (document, reverts) = (st.uid, st.reverts);
    let art = match &ids {
        Some(ids) => ids.as_array().is_some_and(|a| !a.is_empty()),
        None => !st.selection.is_empty(),
    };
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let fields =
        DialogFields::from_pairs([("type", FieldValue::Text(if art { "art" } else { "calligraphic" }.into())), ("__art", FieldValue::Bool(art))]);
    let (rows, title) = (params(art), Label::from(tl!("New Brush")));
    // PLAN: `HostedParamDialog::new` takes (ctx, key, fields, build); the sheet's (KIND, title, build) has no such form.
    let dialog =
        HostedParamDialog::new(&ctx, KIND, fields, move |f| ParamDialog::new(KIND, title.clone(), rows.clone()).values(Bind::bound(f))).held_ok();
    host::open_held(app, dialog, move |app, answer| {
        let Some(source) = app.session.active().filter(|st| st.uid == document) else {
            return Err(tl_later!("Return to the original drawing to make the brush").into());
        };
        if source.reverts != reverts {
            return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").into());
        }
        confirm(app, &answer.fields, ids.clone())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

/// Does a brush of type `ty` need art?
fn needs_art(ty: &str) -> bool {
    matches!(ty, "scatter" | "art" | "pattern")
}

/// The type the fields choose: `type`, or Calligraphic when it names none.
fn chosen(d: &DialogFields) -> &'static str {
    let ty = d.text("type").unwrap_or_default();
    TYPES.into_iter().find(|t| *t == ty).unwrap_or("calligraphic")
}

/// A representative built-in brush definition for previewing brush type `ty` in New Brush.
fn sample_def(ty: &str) -> Value {
    let preferred = match ty {
        "calligraphic" => "6 pt. Flat",
        "scatter" => "Confetti",
        "art" => "Tapered Stroke",
        "bristle" => "Bristle Round",
        _ => "Chain",
    };
    let lib = vectorcraft_brush::defaults();
    let brush = lib.iter().find(|b| b.name == preferred).or_else(|| lib.iter().find(|b| b.kind.type_id() == ty));
    brush.and_then(|b| serde_json::to_value(b).ok()).unwrap_or_default()
}

/// The width and the height of the stroke sample, as a ratio.
const SAMPLE: (u16, u16) = (40, 10);

/// The rows: the five types, a live stroke sample of the chosen type, those that need art off when
/// there is none, and the note that says why.
fn params(art: bool) -> Vec<Param> {
    let labels = [tl!("Calligraphic Brush"), tl!("Scatter Brush"), tl!("Art Brush"), tl!("Bristle Brush"), tl!("Pattern Brush")];
    let options = TYPES.into_iter().zip(labels).map(|(ty, label)| (ty.to_string(), Label::from(label))).collect();
    let mut kind = Param::new("type", "", ParamKind::radio(options, Some("calligraphic".into())));
    if !art {
        kind = kind.disabled_options(TYPES.into_iter().filter(|ty| needs_art(ty)));
    }
    let preview = Param::custom("preview", "", |ui, fields, _| {
        let def = sample_def(chosen(fields));
        let extent = brush_options::sample_extent(ui, SAMPLE);
        brush_options::sample_stack(extent)
            .show(ui, |ui, _| {
                Picture::painter(tl!("Brush Preview"), brush_options::ratio(SAMPLE), |cx, rect| {
                    crate::panels::brushes::paint_definition(cx, rect, None, &def);
                })
                .extent(extent)
                .show(ui);
            })
            .output
    })
    .full_width();
    vec![
        kind,
        preview,
        Param::read_only_text("note", "", tl!("Select art to make a scatter, art or pattern brush.")).full_width().visible_when("__art", false),
    ]
}

/// OK: the chosen type's Brush Options for the new brush. A type that needs art, without art,
/// keeps the dialog open (automation can set such a type without art).
fn confirm(app: &mut VectorcraftApp, d: &DialogFields, ids: Option<Value>) -> Result<(), String> {
    let ty = chosen(d);
    if needs_art(ty) && !d.bool("__art").unwrap_or(false) {
        return Err("nothing selected".into());
    }
    brush_options::open_new(app, ty, ids).map(|_| ())
}
