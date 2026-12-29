use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::DialogHost;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};
use vectorcraft_tools::{PointerEvent, PointerKind};

include!("../../tests/support/dialogs/perspective_plane/tests.rs");

#[test]
fn double_clicking_a_plane_widget_opens_its_options_and_ok_moves_it() {
    let mut app = app();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
    app.run("perspective.attach", json!({"ids": [id], "plane": "right"})).unwrap();
    let g = PerspectiveGrid::current(&app.session.active().unwrap().doc);
    let (_, w) = g.plane_widgets().into_iter().find(|(p, _)| *p == Plane::Right).unwrap();
    app.select_tool("perspectiveGrid");
    let view = app.view_info();
    crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::DoubleClick, w.x, w.y), view);
    let (_, fields) = the_dialog(&app);
    assert_eq!((fields["plane"].as_str(), fields["location"].as_f64()), (Some("right"), Some(0.0)));
    set(&app, "location", json!(40.0));
    set(&app, "objects", json!("copy"));
    ok(&mut app);
    let doc = &app.session.active().unwrap().doc;
    assert_eq!(PerspectiveGrid::current(doc).right_offset, 40.0);
    assert_eq!(doc.layers[0].children().unwrap().len(), 2, "copied");
    // The UI command opens it too; unknown planes are refused.
    host(&app, |h| h.open_dialogs().iter().map(|d| d.id).collect::<Vec<_>>())
        .into_iter()
        .for_each(|id| drop(host(&app, |h| h.take_by_id::<HostedParamDialog>(id))));
    app.run("ui.perspectivePlane", json!({"plane": "ground"})).unwrap();
    assert_eq!(the_dialog(&app).1["plane"], "ground");
    assert_eq!(title(Plane::Ground), "Horizontal Plane");
    assert!(app.run("ui.perspectivePlane", json!({"plane": "up"})).is_err());
}

/// The options of a plane and Save Grid as Preset show nothing of the default grid when the document's own
/// can't be read.
#[test]
fn dialogs_of_the_grid_do_not_open_on_one_that_cannot_be_read() {
    use vectorcraft_tools::distort::perspective::DOC_KEY;

    let mut app = app();
    app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.unknown.get_mut(DOC_KEY).unwrap()["plane"] = json!("ceiling");
    for (command, params) in [("ui.perspectivePlane", json!({"plane": "left"})), ("ui.savePerspectivePreset", json!({}))] {
        let error = app.run(command, params).unwrap_err();
        assert!(error.contains("ceiling"), "{command}: {error}");
    }
    assert!(host(&app, |h| h.open_dialogs().is_empty()));
}
