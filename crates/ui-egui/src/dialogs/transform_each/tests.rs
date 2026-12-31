use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog};
use craft::ui::runtime::memory::set_saved_value;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

include!("../../tests/support/dialogs/transform_each/tests.rs");

#[test]
fn copy_stays_on_the_opening_document() {
    let (mut h, _) = open_with_two_documents();
    set(&mut h, "preview", json!(false));
    set(&mut h, "moveH", json!(100));
    h.run_steps(2);
    h.state_mut().run("document.activate", json!({"index": 1})).unwrap();
    let other = h.state().session.doc().unwrap().doc.clone();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
    h.run_steps(4);
    assert_eq!(h.state().session.doc().unwrap().doc, other, "Copy must leave the other document unchanged");
    assert!(!h.state().object_dialogs.each.as_ref().unwrap().copying, "a refused Copy is not kept for the next OK");

    h.state_mut().run("document.activate", json!({"index": 0})).unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
    h.run_steps(4);
    assert_eq!(h.state().session.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
}

/// After File > Revert, Copy does not copy the restored square either.
#[test]
fn copy_refuses_its_draft_after_file_revert() {
    let (mut h, _, _dir) = open_on_a_saved_document("transform-each-copy-revert");
    set(&mut h, "preview", json!(false));
    set(&mut h, "moveH", json!(100));
    h.run_steps(2);
    // With Preview off the document has no unsaved change to revert yet.
    h.state_mut().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();

    revert_and_reselect(&mut h);
    let restored = h.state().session.doc().unwrap().doc.clone();
    let undo = h.state().session.doc().unwrap().history.undo.len();
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
    h.run_steps(4);
    assert_eq!(h.state().session.doc().unwrap().doc, restored, "Copy must leave the restored document unchanged");
    assert_eq!(h.state().session.doc().unwrap().history.undo.len(), undo, "Copy must record no undo step");
    assert!(h.state().object_dialogs.each.is_some(), "the dialog stays open");
    assert!(!h.state().object_dialogs.each.as_ref().unwrap().copying, "a refused Copy is not kept for the next OK");
    assert_refused_for_the_revert(&h);
}

#[test]
fn ok_transforms_each_and_keeps_the_scale_options() {
    let (mut app, node) = square_app();
    app.run("prefs.set", json!({"key": "scaleStrokes", "value": true})).unwrap();
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    assert_eq!(field(&h, "strokes"), Some(FieldValue::Bool(true)), "the checkboxes start from the preferences");
    set(&mut h, "scaleH", json!(200));
    set(&mut h, "scaleV", json!(200));
    set(&mut h, "strokes", json!(false));
    confirm(&mut h);
    let app = h.state_mut();
    assert!(app.object_dialogs.each.is_none());
    assert!(!app.session.prefs.scale_strokes, "OK keeps the option as the preference");
    let n = app.session.doc().unwrap().doc.node(node).unwrap().clone();
    assert!((n.geometric_bounds().unwrap().width() - 100.0).abs() < 1e-6);
    assert_eq!(n.appearance.stroke_width(), 1.0, "strokes kept their weight");
    let (cmd, p) = app.session.journal.last().unwrap();
    assert_eq!((cmd.as_str(), &p["strokes"], &p["objects"]), (CMD, &json!(false), &json!(true)), "#1448: Transform Objects goes along");
}

/// A dialog that opens with the link on keeps the proportions of the scales it opens on, so a
/// scale set before the first frame (`ui.dialog.set`) follows it.
#[test]
fn a_link_that_opens_on_keeps_the_proportions_it_opens_on() {
    let (app, _) = square_app();
    let mut h = start(app);
    let kept =
        DialogFields::from_pairs([("scaleH", FieldValue::Number(100.0)), ("scaleV", FieldValue::Number(200.0)), (LINK, FieldValue::Bool(true))]);
    set_saved_value(&h.ctx, &EACH_KEY, Some(kept));
    open(h.state_mut());
    set(&mut h, "scaleH", json!(50));
    h.run_steps(2);
    assert_eq!(number(&h, "scaleV"), 100.0, "the other scale followed at the proportions it opened on");
}

/// A move kept from an infinite canvas opens at the farthest move the canvas of this document takes.
#[test]
fn a_kept_move_past_the_limit_opens_at_the_limit() {
    let (app, _) = square_app();
    let mut h = start(app);
    let kept = DialogFields::from_pairs([("moveH", FieldValue::Number(12_000_000.0)), ("moveV", FieldValue::Number(-20.0))]);
    set_saved_value(&h.ctx, &EACH_KEY, Some(kept));
    open(h.state_mut());
    h.run_steps(2);
    assert_eq!((number(&h, "moveH"), number(&h, "moveV")), (10_000_000.0, -20.0));
}

#[test]
fn absolute_move_preserves_sides_past_the_scale_limit() {
    let (mut app, node) = square_app();
    app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
    app.run("object.setBounds", json!({"width": 12_000_000, "height": 13_000_000})).unwrap();
    let bounds = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node).unwrap().geometric_bounds().unwrap();
    let before = bounds(&app);
    assert!(before.width() > 1e7 && before.height() > 1e7);
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    set(&mut h, "relative", json!(false));
    set(&mut h, "moveH", json!(40));
    confirm(&mut h);
    assert!(h.state().object_dialogs.each.is_none());
    let after = bounds(h.state());
    assert_eq!(after, before + craft_geom::Vec2::new(40.0, 0.0));
}

#[test]
fn transform_again_repeats_a_dialog_move_on_an_infinite_canvas() {
    let (mut app, node) = square_app();
    app.run("document.setup", json!({"canvas": "infinite"})).unwrap();
    let x = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node).unwrap().geometric_bounds().unwrap().x0;
    let start_x = x(&app);
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    set(&mut h, "preview", json!(true));
    set(&mut h, "moveH", json!(12_000_000));
    h.run_steps(2);
    assert!(h.state().session.in_interaction());
    confirm(&mut h);
    let app = h.state_mut();
    let moved = x(app) - start_x;
    assert_eq!(moved, 12_000_000.0);
    app.run("object.transformAgain", json!({})).unwrap();
    assert_eq!(x(app) - start_x, 2.0 * moved);
}

/// #1732: the dialog opens on the values it was last confirmed with (as Move and Offset Path
/// do), but never on Copy.
#[test]
fn it_reopens_on_the_values_confirmed_last() {
    let (app, _) = square_app();
    let mut h = start(app);
    open(h.state_mut());
    h.run_steps(2);
    for (k, v) in [
        ("scaleH", json!(150)),
        ("moveH", json!(20)),
        ("rotate", json!(15)),
        ("reflectX", json!(true)),
        ("random", json!(true)),
        ("reference", json!(0)),
        ("objects", json!(false)),
    ] {
        set(&mut h, k, v);
    }
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Copy").click();
    h.run_steps(4);
    assert!(h.state().object_dialogs.each.is_none());
    open(h.state_mut());
    h.run_steps(2);
    for (k, v) in [("scaleH", 150.0), ("scaleV", 100.0), ("moveH", 20.0), ("rotate", 15.0), ("reference", 0.0)] {
        assert_eq!(number(&h, k), v, "{k}");
    }
    for (k, v) in [("reflectX", true), ("reflectY", false), ("random", true), ("objects", false)] {
        assert_eq!(field(&h, k), Some(FieldValue::Bool(v)), "{k}");
    }
    assert!(!h.state().object_dialogs.each.as_ref().unwrap().copying, "Copy isn't remembered");
    // Cancel keeps nothing new.
    set(&mut h, "scaleH", json!(300));
    let (ctx, id) = (h.ctx.clone(), id(&h));
    h.state().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id));
    h.run_steps(3);
    open(h.state_mut());
    h.run_steps(2);
    assert_eq!(number(&h, "scaleH"), 150.0);
}
