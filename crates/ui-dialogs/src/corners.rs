//! Corners: double-clicking a Live Corners widget (or `ui.corners`) sets the corner kind and
//! radius of a path's corners: the picked ones (the Direct-Selected ones, else every corner), or
//! the double-clicked widget's corner alone when Direct Selection did not pick it. OK runs
//! `object.setLiveShape` for them, one undo step.
//!
//! Fields: `id`, `corners` (anchor indices of the path with its corners uncut: a rectangle's 0–3
//! from the top-left clockwise), `kind` ("round", "invertedRound" or "chamfer"), `radii`
//! ("relative" or "absolute") and `radius` (pt, or percent while relative). While the corners
//! differ in kind or radius, that field is mixed and OK leaves it as it is.

use std::collections::BTreeSet;

use craft::ui::contract::Bind;
use craft::ui::dialog::whole_number;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft_geom::shapes::CornerKind;
use serde_json::{Value, json};
use vectorcraft_engine::doc::{LiveCorners, NodeId};

use super::host::open_held;
use crate::VectorcraftApp;
use crate::canvas::general_lengths;

/// The dialog kind of Corners (the corner widgets' double-click).
pub const KIND: &str = vectorcraft_tools::corners::DIALOG;

/// Open Corners for `{id?, corners?, recoverRoundedCorners?}`: the path `id` (default: the
/// selected one) and its `corners` (default: the selected corners), filled in with their kind
/// and radius. Recovery includes recognizable circular corners on expanded paths.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let st = app.session().active().ok_or("no document")?;
    let id = match p.get("id") {
        Some(v) => NodeId(whole_number(v).ok_or_else(|| format!("object ids are non-negative integers, not {v}"))?),
        None => match st.selection.objects[..] {
            [id] => id,
            _ => return Err("select one path, or give its `id`".into()),
        },
    };
    let recover = p["recoverRoundedCorners"] == true;
    let Some(live) = st.doc.node(id).and_then(|node| if recover { LiveCorners::for_widgets(node) } else { LiveCorners::of(node) }) else {
        return Err("Corners edits the corners of a path".into());
    };
    let corners: BTreeSet<usize> = match p.get("corners") {
        Some(v) => v
            .as_array()
            .and_then(|a| a.iter().map(whole_number).collect())
            .ok_or_else(|| format!("`corners` must be an array of anchor indices, not {v}"))?,
        None => live.picked(st.selection.partial(id)),
    };
    // Every corner given is one of the path's: none is left out of the edit.
    if corners.is_empty() || !corners.iter().all(|k| live.corner(*k).is_some()) {
        return Err("give corners of the path: anchors where its sides meet at an angle".into());
    }
    let (radius, kind) = live.style(&corners);
    let relative = st.doc.node(id).and_then(|n| n.live_shape()).map(|l| l.radii_relative()).unwrap_or(false);
    // A relative radius is the first corner's fraction, as a percentage.
    let radius = radius.and_then(|r| if relative { corners.iter().find_map(|k| live.corner(*k).map(|_| live.radius(*k) * 100.0)) } else { Some(r) });
    let mut fields = DialogFields::new();
    fields.set("id", FieldValue::Json(json!(id.0)));
    fields.set("corners", FieldValue::Json(json!(corners)));
    if recover {
        fields.set("recoverRoundedCorners", FieldValue::Json(json!(true)));
    }
    fields.set("radii", FieldValue::Text(if relative { "relative" } else { "absolute" }.into()));
    match kind {
        Some(k) => fields.set("kind", FieldValue::Text(kind_id(k))),
        None => fields.set_mixed("kind"),
    }
    match radius {
        Some(r) => fields.set("radius", FieldValue::Number(r)),
        None => fields.set_mixed("radius"),
    }
    let ctx = app.ui_ctx().ok_or("no window")?;
    let lengths = general_lengths(app);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        dialog(fields.text("radii") == Some("relative"), lengths).values(Bind::bound(fields))
    });
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

/// The id a corner kind has in the fields and in `object.setLiveShape`.
fn kind_id(k: CornerKind) -> String {
    json!(k).as_str().map(str::to_owned).unwrap_or_default()
}

/// The dialog over its rows; the radius row is a percentage while the radii are relative, a length otherwise.
fn dialog<'a>(relative: bool, lengths: LengthUnits) -> ParamDialog<'a> {
    let kinds = CornerKind::ALL.iter().map(|k| (kind_id(*k), kind_label(*k).into())).collect();
    let radius = if relative {
        Param::new("radius", tl!("Radius:"), ParamKind::number(Some(0.0), Some(100.0), 0.0, 1.0, 1)).unit(UnitKind::Percent)
    } else {
        Param::number("radius", tl!("Radius:"), 0.0, 1.0, 3).length(lengths).bounds(Some(0.0), None)
    };
    let radii = vec![("relative".to_owned(), tl!("Relative").into()), ("absolute".to_owned(), tl!("Absolute").into())];
    let params = vec![
        Param::new("kind", tl!("Corner:"), ParamKind::radio(kinds, None)),
        Param::new("radii", "", ParamKind::radio(radii, None)).options_in_row(),
        radius,
    ];
    ParamDialog::new(KIND, tl!("Corners"), params)
}

/// A corner kind's name, in the UI language.
pub fn kind_label(k: CornerKind) -> &'static str {
    match k {
        CornerKind::Round => tl!("Round"),
        CornerKind::InvertedRound => tl!("Inverted Round"),
        CornerKind::Chamfer => tl!("Chamfer"),
    }
}

/// A key a row without a control keeps (`id`, `corners`), as JSON.
fn json_field(fields: &DialogFields, key: &str) -> Value {
    match fields.get(key) {
        Some(FieldValue::Json(v)) => v.clone(),
        Some(FieldValue::Grid(g)) => json!(g),
        _ => Value::Null,
    }
}

/// OK: sets the corners' kind and radius; a mixed field is absent from the answer and stays as it is.
fn ok(app: &mut VectorcraftApp, result: &ParamResult) -> Result<(), String> {
    let f = &result.fields;
    let relative = f.text("radii") == Some("relative");
    let mut p = json!({"id": json_field(f, "id"), "corners": json_field(f, "corners"), "relativeRadii": relative});
    let recover = json_field(f, "recoverRoundedCorners") == true;
    if recover {
        p["recoverRoundedCorners"] = json!(true);
    }
    if let Some(k) = f.text("kind") {
        p["kind"] = json!(k);
    }
    let Some(r) = f.number("radius") else {
        return app.run("object.setLiveShape", p).map(|_| ());
    };
    if !relative {
        p["radius"] = json!(r);
        return app.run("object.setLiveShape", p).map(|_| ());
    }
    // Relative: the percentage is of each corner's own maximum, so corners with different
    // maximums (a star's points and its inner corners) get different lengths. Corners of the
    // same length share one `object.setLiveShape`; several run as one undo step.
    let id = NodeId(json_field(f, "id").as_u64().unwrap_or(0));
    let st = app.session().active().ok_or("no document")?;
    let mut lengths: Vec<(f64, Vec<usize>)> = vec![];
    if let Some(lc) = st.doc.node(id).and_then(|node| if recover { LiveCorners::for_widgets(node) } else { LiveCorners::of(node) }) {
        let corners: BTreeSet<usize> = serde_json::from_value(json_field(f, "corners")).unwrap_or_default();
        for k in corners {
            let len = (r / 100.0).clamp(0.0, 1.0) * lc.corner(k).map(|c| c.max_radius()).unwrap_or(0.0);
            match lengths.iter_mut().find(|(l, _)| (*l - len).abs() < 1e-9) {
                Some((_, ks)) => ks.push(k),
                None => lengths.push((len, vec![k])),
            }
        }
    }
    match &lengths[..] {
        [] => {
            p["radius"] = json!(r);
            app.run("object.setLiveShape", p).map(|_| ())
        }
        [(len, _)] => {
            p["radius"] = json!(len);
            app.run("object.setLiveShape", p).map(|_| ())
        }
        _ => {
            let commands: Vec<Value> = lengths
                .iter()
                .map(|(len, ks)| {
                    let mut step = p.clone();
                    step["corners"] = json!(ks);
                    step["radius"] = json!(len);
                    json!({"command": "object.setLiveShape", "params": step})
                })
                .collect();
            app.run("command.batch", json!({"label": "Live Shape", "commands": commands})).map(|_| ())
        }
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, Value};

    /// `json_field` of this module.
    pub fn json_field(fields: &DialogFields, key: &str) -> Value {
        super::json_field(fields, key)
    }
}
