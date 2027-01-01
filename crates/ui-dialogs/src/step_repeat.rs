//! Object → Step and Repeat: copies of the selection on a grid or filling a sheet, with the gaps
//! between the cut paths, every other column or row turned by 180° (`object.stepAndRepeat`),
//! previewed live on the canvas.
//!
//! Fields: `rows`, `columns`, `gapX`, `gapY` (pt), `margin` (pt), `fill` (as many as fit the
//! artboard), `rotate` (`none`, `columns` or `rows`), `cutId` (an object of the selection, or
//! empty for the selection itself), `spacing` (bounds or actual cut contour), `cutLayer` (optional
//! destination) and `cutStroke` (an optional solid swatch for cuts sent to that layer), and optional
//! measured cut bridges.

use craft::ui::contract::Bind;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use serde_json::{Map, Value, json};

use super::host::{HeldOptions, open_held_with};
use super::preview::LivePreview;
use crate::VectorcraftApp;

/// The command the dialog runs.
pub const CMD: &str = "object.stepAndRepeat";

/// An open Step and Repeat.
pub struct Open {
    /// The dialog on the host.
    pub id: DialogId,
    /// The preview of the copies.
    pub preview: LivePreview,
    /// The opening document's uid and revert count.
    document: (u64, u64),
}

impl Open {
    fn in_source(&self, app: &VectorcraftApp) -> bool {
        app.session().active().is_some_and(|doc| (doc.uid, doc.reverts) == self.document)
    }

    /// Why OK is refused while the opening document is not the active one, after a revert too.
    fn away(&self, app: &mut VectorcraftApp) -> Option<String> {
        if self.in_source(app) {
            return None;
        }
        let (uid, _) = self.document;
        if app.session().active().is_some_and(|doc| doc.uid == uid) {
            app.status("The document was reverted. Reopen this dialog to continue.");
            Some(tl_later!("The document was reverted. Reopen this dialog to continue.").into())
        } else if app.session().documents().iter().any(|doc| doc.uid == uid) {
            Some("switch back to the document where Step and Repeat was opened".into())
        } else {
            Some("the document where Step and Repeat was opened has closed".into())
        }
    }
}

/// Rolls back the preview of an open dialog and drops its record.
fn cancel_open(app: &mut VectorcraftApp) {
    if let Some(open) = app.object_dialogs_step_mut().take()
        && open.in_source(app)
    {
        open.preview.cancel(app);
    }
}

fn cut_ids(doc: &vectorcraft_doc::Document, selected: &[vectorcraft_doc::NodeId]) -> Vec<(u64, String)> {
    let mut out = vec![];
    for id in selected {
        if let Some(n) = doc.node(*id) {
            n.walk(&mut |c| out.push((c.id.0, c.display_name())));
        }
    }
    out
}

fn cut_options(app: &VectorcraftApp) -> Vec<(String, Label)> {
    let mut out = vec![(String::new(), Label::from(tl!("Selection")))];
    if let Some(st) = app.session().active() {
        out.extend(cut_ids(&st.doc, &st.selection.objects).into_iter().map(|(id, name)| (id.to_string(), Label::from(name))));
    }
    out
}

fn stroke_options(app: &VectorcraftApp) -> Vec<(String, Label)> {
    let mut out = vec![(String::new(), Label::from(tl!("Keep Stroke")))];
    if let Some(st) = app.session().active() {
        out.extend(
            st.doc
                .swatches_iter()
                .filter(|swatch| swatch.paint.color().is_some())
                .map(|swatch| (swatch.name.clone(), Label::from(swatch.name.clone()))),
        );
    }
    out
}

fn cut_layer(fields: &DialogFields) -> Option<&str> {
    fields.text("cutLayer").map(str::trim).filter(|name| !name.is_empty())
}

fn rows(lengths: LengthUnits, cuts: Vec<(String, Label)>, strokes: Vec<(String, Label)>) -> Vec<Param> {
    let len = |key: &str, label: &'static str| Param::number(key, label, 0.0, 1.0, 2).length(lengths);
    vec![
        Param::new("rows", tl!("Rows"), ParamKind::int(Some(1), Some(500), 2)).enabled_when("fill", false),
        Param::new("columns", tl!("Columns"), ParamKind::int(Some(1), Some(500), 2)).enabled_when("fill", false).beside_previous(),
        len("gapX", tl!("Horizontal Gap")),
        len("gapY", tl!("Vertical Gap")),
        Param::new("cutId", tl!("Cut Path"), ParamKind::choice(cuts, Some(String::new()))),
        Param::new(
            "spacing",
            tl!("Measure Gaps Between"),
            ParamKind::choice(
                vec![("bounds".into(), Label::from(tl!("Bounds"))), ("contour".into(), Label::from(tl!("Cut Contours")))],
                Some("bounds".into()),
            ),
        ),
        // Update the condition in the staged fields so it applies to later entries in the same request.
        Param::new("cutLayer", tl!("Cut Layer"), ParamKind::text("")).on_change(|fields| {
            fields.set("__hasCutLayer", FieldValue::Bool(cut_layer(fields).is_some()));
        }),
        Param::new("cutStroke", tl!("Cut Stroke Swatch"), ParamKind::choice(strokes, Some(String::new()))).enabled_when("__hasCutLayer", true),
        Param::new("fill", tl!("Fill the Artboard"), ParamKind::bool(false)),
        len("margin", tl!("Margin")).enabled_when("fill", true).beside_previous(),
        Param::new(
            "rotate",
            tl!("Rotate 180°"),
            ParamKind::choice(
                vec![
                    ("none".into(), Label::from(tl!("None"))),
                    ("columns".into(), Label::from(tl!("Every Other Column"))),
                    ("rows".into(), Label::from(tl!("Every Other Row"))),
                ],
                Some("none".into()),
            ),
        ),
        Param::new(
            "bridges",
            tl!("Bridges"),
            ParamKind::choice(
                vec![
                    ("none".into(), Label::from(tl!("None"))),
                    ("count".into(), Label::from(tl!("By Count"))),
                    ("spacing".into(), Label::from(tl!("By Spacing"))),
                ],
                Some("none".into()),
            ),
        ),
        Param::new("bridgeCount", tl!("Bridge Count"), ParamKind::int(Some(1), Some(512), 4))
            .enabled_when("bridges", FieldValue::Text("count".into())),
        Param::number("bridgeSpacing", tl!("Maximum Bridge Spacing"), 36.0, 1.0, 2)
            .length(lengths)
            .enabled_when("bridges", FieldValue::Text("spacing".into())),
        Param::number("bridgeWidth", tl!("Bridge Width"), 2.25, 0.1, 3)
            .length(lengths)
            .enabled_when_in("bridges", [FieldValue::Text("count".into()), FieldValue::Text("spacing".into())]),
        Param::new(
            "bridgePlacement",
            tl!("Bridge Placement"),
            ParamKind::choice(
                vec![("even".into(), Label::from(tl!("Evenly Along the Path"))), ("extremes".into(), Label::from(tl!("Top, Bottom and Sides")))],
                Some("even".into()),
            ),
        )
        .enabled_when_in("bridges", [FieldValue::Text("count".into()), FieldValue::Text("spacing".into())]),
    ]
}

/// The fields a new dialog starts with.
pub fn fields() -> DialogFields {
    DialogFields::from_pairs([
        ("rows", FieldValue::Int(2)),
        ("columns", FieldValue::Int(2)),
        ("gapX", FieldValue::Number(12.0)),
        ("gapY", FieldValue::Number(12.0)),
        ("margin", FieldValue::Number(0.0)),
        ("fill", FieldValue::Bool(false)),
        ("cutId", FieldValue::Text(String::new())),
        ("spacing", FieldValue::Text("bounds".into())),
        ("cutLayer", FieldValue::Text(String::new())),
        ("__hasCutLayer", FieldValue::Bool(false)),
        ("cutStroke", FieldValue::Text(String::new())),
        ("rotate", FieldValue::Text("none".into())),
        ("bridges", FieldValue::Text("none".into())),
        ("bridgeCount", FieldValue::Int(4)),
        ("bridgeSpacing", FieldValue::Number(36.0)),
        ("bridgeWidth", FieldValue::Number(2.25)),
        ("bridgePlacement", FieldValue::Text("even".into())),
    ])
}

fn count(f: &DialogFields, key: &str) -> u64 {
    f.int(key).or_else(|| f.number(key).map(|n| n as i64)).unwrap_or(1).max(1) as u64
}

fn params(f: &DialogFields) -> Value {
    let mut p = Map::new();
    p.insert("rows".into(), json!(count(f, "rows")));
    p.insert("columns".into(), json!(count(f, "columns")));
    for k in ["gapX", "gapY", "margin"] {
        p.insert(k.into(), json!(f.number(k).unwrap_or(0.0)));
    }
    p.insert("fill".into(), json!(f.bool("fill").unwrap_or(false)));
    p.insert("rotate".into(), json!(f.text("rotate").unwrap_or("none")));
    if let Some(id) = f.text("cutId").and_then(|t| t.parse::<u64>().ok()) {
        p.insert("cutId".into(), json!(id));
    }
    if f.text("spacing") == Some("contour") {
        p.insert("spacing".into(), json!("contour"));
    }
    if let Some(layer) = cut_layer(f) {
        p.insert("cutLayer".into(), json!(layer));
        if let Some(swatch) = f.text("cutStroke").filter(|text| !text.is_empty()) {
            p.insert("cutStroke".into(), json!({"swatch": swatch}));
        }
    }
    if let Some(mode @ ("count" | "spacing")) = f.text("bridges") {
        let mut bridges = json!({"width": f.number("bridgeWidth").unwrap_or(2.25), "placement": f.text("bridgePlacement").unwrap_or("even")});
        bridges[mode] = if mode == "count" { json!(count(f, "bridgeCount")) } else { json!(f.number("bridgeSpacing").unwrap_or(36.0)) };
        p.insert("bridges".into(), bridges);
    }
    Value::Object(p)
}

/// Opens Step and Repeat on the selected art.
pub fn open(app: &mut VectorcraftApp) {
    let _ = try_open(app);
}

fn try_open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    // Rolls back the preview of a dialog this one replaces, before the cut paths are listed.
    cancel_open(app);
    let document = app.session().active().map(|doc| (doc.uid, doc.reverts)).ok_or("no document")?;
    let lengths = LengthUnits::new(UnitKind::Points, super::rearrange_artboards::length_kind(app.session().general_unit()), 72.0);
    let lengths = crate::fields::bare_points(lengths, app.session().prefs.numbers_without_units_are_points);
    let cuts = cut_options(app);
    let strokes = stroke_options(app);
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    let dialog = HostedParamDialog::command(&ctx, CMD, fields(), move |fields| {
        let dialog = ParamDialog::command(CMD, tl!("Step and Repeat"), rows(lengths, cuts.clone(), strokes.clone()))
            .previews(true)
            .values(Bind::bound(fields));
        match canvas {
            Some(canvas) => dialog.canvas(canvas),
            None => dialog,
        }
    });
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let mut open = app.object_dialogs_step_mut().take().ok_or("the dialog is closed")?;
        if let Some(reason) = open.away(app) {
            *app.object_dialogs_step_mut() = Some(open);
            return Err(reason);
        }
        let done = std::mem::take(&mut open.preview).commit(app, CMD, params(&result.fields));
        if done.is_err() {
            *app.object_dialogs_step_mut() = Some(open);
        }
        done.map(|_| ())
    };
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(cancel_open);
    let id = open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).ok_or("no window")?;
    *app.object_dialogs_step_mut() = Some(Open { id, preview: LivePreview::default(), document });
    Ok(Value::Null)
}

/// Each frame: previews the dialog's values on the opening document while Preview is on. Another
/// document, or the opening one after a revert, gets no preview.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    if !app.object_dialogs_step().as_ref().is_some_and(|open| open.in_source(app)) {
        return;
    }
    let Some(mut open) = app.object_dialogs_step_mut().take() else { return };
    let shown =
        app.dialogs().and_then(|host| host.with(|h| h.get_by_id::<HostedParamDialog>(open.id).map(|d| (d.is_previewing(), params(d.fields())))));
    if let Some((on, p)) = shown {
        let _ = open.preview.run(app, on, "Step and Repeat", CMD, &p);
    }
    *app.object_dialogs_step_mut() = Some(open);
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, Value};

    /// `cut_ids` of this module.
    pub fn cut_ids(doc: &vectorcraft_doc::Document, selected: &[vectorcraft_doc::NodeId]) -> Vec<(u64, String)> {
        super::cut_ids(doc, selected)
    }

    /// `params` of this module.
    pub fn params(f: &DialogFields) -> Value {
        super::params(f)
    }
}
