use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::addons::dialogs::tests::{confirm, dialog_id, frame, open_item, read, set};

/// A window's app with three type objects in a column, selected.
fn app() -> (VectorcraftApp, Vec<u64>) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ids: Vec<u64> = (0..3)
        .map(|i| app.run("text.create", json!({"x": 40, "y": 60 + 40 * i, "text": "Seat 0", "size": 20})).unwrap()["id"].as_u64().unwrap())
        .collect();
    app.run("select.set", json!({"ids": ids})).unwrap();
    (app, ids)
}

fn texts(app: &VectorcraftApp, ids: &[u64]) -> Vec<String> {
    let state = app.session.active().unwrap();
    ids.iter()
        .map(|id| match &state.doc.node(vectorcraft_doc::NodeId(*id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
            _ => panic!("not text"),
        })
        .collect()
}

/// Digits takes input only while Leading Zeros and Fixed Number of Digits are both on, since the
/// command gets `digits` only then.
#[test]
fn digits_takes_input_only_with_leading_zeros() {
    let (app, _) = app();
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    open_item(&mut panel.app(), "Type Tools", "Make Numbers Sequence…");
    panel.frame();
    let dialog = dialog_id(&panel.app());
    set(&panel.app(), dialog, "fixedDigits", json!(true));
    panel.frame();
    assert!(panel.enabled("Digits"));
    set(&panel.app(), dialog, "leadingZeros", json!(false));
    panel.frame();
    assert!(read(&panel.app(), dialog, super::params).get("digits").is_none());
    assert!(!panel.enabled("Digits"), "with Leading Zeros off the command gets no digits");
}

/// The dialog's fields reach the command: an end and fixed digits only when turned on, and OK
/// numbers the objects as one undo step.
#[test]
fn the_dialog_numbers_the_selection_on_ok() {
    let (mut app, ids) = app();
    let undo = app.session.active().unwrap().history.undo.len();
    open_item(&mut app, "Type Tools", "Make Numbers Sequence…");
    let dialog = dialog_id(&app);
    let p = read(&app, dialog, super::params);
    assert!(p.get("end").is_none() && p.get("digits").is_none(), "to the last text, auto digits: {p}");
    for (key, value) in [("start", json!(5.0)), ("replace", json!("numbers")), ("fixedDigits", json!(true)), ("digits", json!(2))] {
        set(&app, dialog, key, value);
    }
    set(&app, dialog, "toLast", json!(false));
    set(&app, dialog, "end", json!(6.0));
    frame(&mut app);
    let p = read(&app, dialog, super::params);
    assert_eq!(
        (p["start"].clone(), p["end"].clone(), p["digits"].clone(), p["replace"].clone()),
        (json!(5.0), json!(6.0), json!(2), json!("numbers"))
    );
    let mut expected = self::app();
    expected.0.run(super::COMMAND, p).unwrap();
    let want = texts(&expected.0, &expected.1);
    assert_eq!(want, ["Seat 05", "Seat 06", "Seat 0"]);
    assert!(confirm(&app, dialog));
    frame(&mut app);
    assert!(!app.any_dialog_open());
    assert_eq!(texts(&app, &ids), want);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
}
