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

pub(crate) const CMD: &str = "object.stepAndRepeat";

pub(crate) struct Open {
    pub id: DialogId,
    pub preview: LivePreview,
    /// The opening document's uid and revert count.
    document: (u64, u64),
}

impl Open {
    fn in_source(&self, app: &VectorcraftApp) -> bool {
        app.session.active().is_some_and(|doc| (doc.uid, doc.reverts) == self.document)
    }

    /// Why OK is refused while the opening document is not the active one, after a revert too.
    fn away(&self, app: &mut VectorcraftApp) -> Option<String> {
        if self.in_source(app) {
            return None;
        }
        let (uid, _) = self.document;
        if app.session.active().is_some_and(|doc| doc.uid == uid) {
            let reason = tl!("The document was reverted. Reopen this dialog to continue.");
            app.status(reason);
            Some(reason.into())
        } else if app.session.documents().iter().any(|doc| doc.uid == uid) {
            Some("switch back to the document where Step and Repeat was opened".into())
        } else {
            Some("the document where Step and Repeat was opened has closed".into())
        }
    }
}

/// Rolls back the preview of an open dialog and drops its record.
fn cancel_open(app: &mut VectorcraftApp) {
    if let Some(open) = app.object_dialogs.step.take()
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
    if let Some(st) = app.session.active() {
        out.extend(cut_ids(&st.doc, &st.selection.objects).into_iter().map(|(id, name)| (id.to_string(), Label::from(name))));
    }
    out
}

fn stroke_options(app: &VectorcraftApp) -> Vec<(String, Label)> {
    let mut out = vec![(String::new(), Label::from(tl!("Keep Stroke")))];
    if let Some(st) = app.session.active() {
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
        Param::new("columns", tl!("Columns"), ParamKind::int(Some(1), Some(500), 2)).enabled_when("fill", false),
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
        len("margin", tl!("Margin")).enabled_when("fill", true),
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

pub(crate) fn open(app: &mut VectorcraftApp) {
    let _ = try_open(app);
}

fn try_open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    // Rolls back the preview of a dialog this one replaces, before the cut paths are listed.
    cancel_open(app);
    let document = app.session.active().map(|doc| (doc.uid, doc.reverts)).ok_or("no document")?;
    let lengths = LengthUnits::new(UnitKind::Points, super::rearrange_artboards::length_kind(app.session.general_unit()), 72.0);
    let lengths = crate::fields::bare_points(lengths, app.session.prefs.numbers_without_units_are_points);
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
        let mut open = app.object_dialogs.step.take().ok_or("the dialog is closed")?;
        if let Some(reason) = open.away(app) {
            app.object_dialogs.step = Some(open);
            return Err(reason);
        }
        let done = std::mem::take(&mut open.preview).commit(app, CMD, params(&result.fields));
        if done.is_err() {
            app.object_dialogs.step = Some(open);
        }
        done.map(|_| ())
    };
    let cancel: Box<dyn FnOnce(&mut VectorcraftApp)> = Box::new(cancel_open);
    let id = open_held_with(app, dialog, ok, HeldOptions { cancel: Some(cancel), ..Default::default() }).ok_or("no window")?;
    app.object_dialogs.step = Some(Open { id, preview: LivePreview::default(), document });
    Ok(Value::Null)
}

/// Each frame: previews the dialog's values on the opening document while Preview is on. Another
/// document, or the opening one after a revert, gets no preview.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    if !app.object_dialogs.step.as_ref().is_some_and(|open| open.in_source(app)) {
        return;
    }
    let Some(mut open) = app.object_dialogs.step.take() else { return };
    let shown =
        app.dialogs().and_then(|host| host.with(|h| h.get_by_id::<HostedParamDialog>(open.id).map(|d| (d.is_previewing(), params(d.fields())))));
    if let Some((on, p)) = shown {
        let _ = open.preview.run(app, on, "Step and Repeat", CMD, &p);
    }
    app.object_dialogs.step = Some(open);
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;

    #[test]
    fn cut_path_is_sent_only_when_one_is_chosen() {
        let mut f = fields();
        assert!(params(&f).get("cutId").is_none());
        f.set("cutId", FieldValue::Text("42".into()));
        assert_eq!(params(&f)["cutId"], json!(42));
    }

    #[test]
    fn contour_spacing_is_sent_only_when_chosen() {
        let mut f = fields();
        assert!(params(&f).get("spacing").is_none());
        f.set("spacing", FieldValue::Text("contour".into()));
        assert_eq!(params(&f)["spacing"], json!("contour"));
        f.set("spacing", FieldValue::Text("bounds".into()));
        assert!(params(&f).get("spacing").is_none());
    }

    #[test]
    fn cut_stroke_swatch_is_sent_only_with_a_named_layer() {
        let mut f = fields();
        assert!(params(&f).get("cutLayer").is_none());
        assert!(params(&f).get("cutStroke").is_none());
        f.set("cutId", FieldValue::Text("42".into()));
        f.set("cutLayer", FieldValue::Text(" Die Cut ".into()));
        assert_eq!(params(&f)["cutLayer"], json!("Die Cut"));
        assert!(params(&f).get("cutStroke").is_none());
        f.set("cutStroke", FieldValue::Text("Magenta".into()));
        assert_eq!(params(&f)["cutStroke"], json!({"swatch": "Magenta"}));
        f.set("cutLayer", FieldValue::Text("   ".into()));
        assert!(params(&f).get("cutLayer").is_none());
        assert!(params(&f).get("cutStroke").is_none());
        assert_eq!(params(&f)["cutId"], json!(42));
    }

    #[test]
    fn cut_choices_reach_objects_nested_in_groups() {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
        let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let c = s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [inner, c]})).unwrap();
        let outer = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let doc = &s.doc().unwrap().doc;
        let ids: Vec<u64> = cut_ids(doc, &[vectorcraft_doc::NodeId(outer)]).into_iter().map(|(i, _)| i).collect();
        assert!([outer, inner, a, b, c].iter().all(|i| ids.contains(i)));
    }

    type Harness = egui_kittest::Harness<'static, VectorcraftApp>;

    /// An app with two documents, each with one selected square, the first one active.
    fn two_documents() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for x in [20, 70] {
            app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
            app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 50, "height": 50})).unwrap();
            app.run("select.all", json!({})).unwrap();
        }
        app.run("document.activate", json!({"index": 0})).unwrap();
        app
    }

    /// A harness that shows the dialog host and runs this module's pump each frame.
    fn start(app: VectorcraftApp) -> Harness {
        let mut ready = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 700.0)).build_ui_state(
            move |ui, app: &mut VectorcraftApp| {
                if !std::mem::replace(&mut ready, true) {
                    crate::testing::install(ui.ctx());
                    app.adopt_context(ui.ctx());
                    return;
                }
                if let Some(dialogs) = app.dialogs() {
                    dialogs.with(|host| host.run(ui));
                }
                pump(app, ui.ctx());
                crate::dialogs::host::pump(app, ui.ctx());
            },
            app,
        );
        h.run_steps(2);
        h
    }

    fn id(h: &Harness) -> DialogId {
        h.state().object_dialogs.step.as_ref().expect("Step and Repeat is open").id
    }

    fn set(h: &mut Harness, key: &str, value: Value) {
        let (ctx, id) = (h.ctx.clone(), id(h));
        h.state().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
        h.run_steps(2);
    }

    fn confirm(h: &mut Harness) {
        let (ctx, id) = (h.ctx.clone(), id(h));
        assert!(h.state().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)) || h.state().object_dialogs.step.is_some());
        h.run_steps(3);
    }

    fn objects(h: &Harness) -> usize {
        h.state().session.doc().unwrap().doc.layers[0].children().unwrap().len()
    }

    #[test]
    fn bridge_modes_preview_and_an_invalid_request_keeps_the_dialog_open() {
        let mut h = start(two_documents());
        open(h.state_mut());
        h.run_steps(2);
        let cut_spans = |h: &Harness| {
            let doc = &h.state().session.doc().unwrap().doc;
            let path = doc.layers[0].children().unwrap()[0].path_data().unwrap();
            path.subpaths.iter().filter(|span| !span.closed).count()
        };
        assert_eq!(cut_spans(&h), 0);
        set(&mut h, "bridges", json!("count"));
        set(&mut h, "bridgeCount", json!(3));
        assert_eq!(cut_spans(&h), 3);
        set(&mut h, "bridges", json!("spacing"));
        set(&mut h, "bridgeSpacing", json!(40.0));
        assert_eq!(cut_spans(&h), 5);
        set(&mut h, "bridgeWidth", json!(40.0));
        confirm(&mut h);
        assert_eq!(cut_spans(&h), 0);
        assert!(h.state().object_dialogs.step.is_some());
        set(&mut h, "bridgeWidth", json!(2.25));
        confirm(&mut h);
        assert_eq!(cut_spans(&h), 5);
        assert!(h.state().object_dialogs.step.is_none());
    }

    #[test]
    fn cut_stroke_picker_requires_a_named_layer() {
        let mut h = start(two_documents());
        open(h.state_mut());
        h.run_steps(2);
        let disabled = |h: &Harness| h.get_by_label("Cut Stroke Swatch").accesskit_node().is_disabled();
        assert!(disabled(&h), "the picker starts disabled");
        set(&mut h, "cutLayer", json!(" Die Cut "));
        assert!(!disabled(&h), "a named layer enables the picker");
        set(&mut h, "cutLayer", json!("   "));
        assert!(disabled(&h), "clearing the name disables the picker again");
    }

    #[test]
    fn clearing_cut_layer_disables_reset() {
        let mut h = start(two_documents());
        open(h.state_mut());
        h.run_steps(2);
        let can_reset = |h: &Harness| h.state().dialogs().unwrap().with(|host| host.can_reset_by_id(id(h)));
        assert!(!can_reset(&h), "the opening values do not need a reset");
        set(&mut h, "cutLayer", json!("Die Cut"));
        assert!(can_reset(&h), "the layer name can be reset");
        set(&mut h, "cutLayer", json!(""));
        assert!(!can_reset(&h), "clearing the layer name restores the opening values");
    }

    #[test]
    fn cut_layer_and_swatch_can_be_set_and_confirmed_in_one_request() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = crate::testing::windowed(two_documents().with_control(rx));
        let ctx = app.ui_ctx.clone().unwrap();
        let cut = app.session.doc().unwrap().selection.objects[0];
        app.run("swatch.new", json!({"name": "Cut Ink", "color": "#ff00ff"})).unwrap();
        open(&mut app);

        let send = |app: &mut VectorcraftApp, params: Value| {
            let (request, reply) = craft::automation::ControlRequest::new("ui.dialog.set", params);
            tx.send(request).unwrap();
            crate::testing::app_frame(app, &ctx, egui::RawInput::default());
            reply.try_recv().expect("the dialog has answered")
        };
        let layer = json!({"field": "cutLayer", "value": " Die Cut "});
        let stroke = json!({"field": "cutStroke", "value": "Cut Ink"});
        let invalid = json!({"field": "cutStroke", "value": "Missing Ink"});
        let reply = send(&mut app, json!({"field": "preview", "value": false}));
        assert_eq!(reply["ok"], true, "{reply}");
        let before = app.session.doc().unwrap().doc.clone();
        let reply = send(&mut app, json!({"fields": [layer, invalid]}));
        assert_eq!(reply["ok"], false, "{reply}");
        let reply = send(&mut app, json!({"fields": [stroke]}));
        assert_eq!(reply["ok"], false, "the refused batch must leave the layer unset: {reply}");
        assert_eq!(app.session.doc().unwrap().doc, before);

        let fields = json!([{"field": "cutId", "value": cut.0.to_string()}, layer, stroke]);
        let reply = send(&mut app, json!({"fields": fields, "action": "confirm"}));
        assert_eq!(reply["ok"], true, "{reply}");
        let doc = &app.session.doc().unwrap().doc;
        let layer = doc.layers.iter().find(|layer| layer.name.as_deref() == Some("Die Cut")).expect("the cut layer was created");
        let cuts = layer.children().unwrap();
        assert!(cuts.iter().any(|node| node.id == cut), "the original contour moved to the named layer");
        assert!(cuts.iter().all(|node| node.appearance.stroke_paint().color().is_some_and(|color| color.to_hex() == "#ff00ff")));
    }

    #[test]
    fn preview_and_ok_stay_on_the_opening_document() {
        let mut h = start(two_documents());
        open(h.state_mut());
        h.run_steps(2);
        set(&mut h, "columns", json!(3));
        assert_eq!(objects(&h), 6, "the opening document previews 2 × 3");

        h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
        let other = h.state().session.doc().unwrap().doc.clone();
        set(&mut h, "columns", json!(4));
        assert_eq!(h.state().session.doc().unwrap().doc, other, "Preview must leave the other document unchanged");
        confirm(&mut h);
        assert_eq!(h.state().session.doc().unwrap().doc, other, "OK must leave the other document unchanged");
        assert!(h.state().object_dialogs.step.is_some(), "the dialog stays open");

        h.state_mut().run("document.activate", json!({"index": 0})).unwrap();
        confirm(&mut h);
        assert!(h.state().object_dialogs.step.is_none(), "OK applies on the opening document");
        assert_eq!(objects(&h), 8);
    }

    #[test]
    fn reopening_rolls_back_the_earlier_preview() {
        let mut h = start(two_documents());
        open(h.state_mut());
        h.run_steps(2);
        set(&mut h, "columns", json!(3));
        assert_eq!(objects(&h), 6);
        open(h.state_mut());
        h.run_steps(2);
        set(&mut h, "preview", json!(false));
        assert_eq!(objects(&h), 1, "the first dialog's preview is rolled back");
        assert!(!h.state().session.in_interaction());
        set(&mut h, "columns", json!(3));
        confirm(&mut h);
        assert!(h.state().object_dialogs.step.is_none(), "OK of the reopened dialog applies");
        assert_eq!(objects(&h), 6);
    }
}
