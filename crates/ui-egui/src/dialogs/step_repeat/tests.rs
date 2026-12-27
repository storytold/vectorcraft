use egui_kittest::kittest::{NodeT, Queryable};

use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::FieldValue;
use serde_json::{Value, json};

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
