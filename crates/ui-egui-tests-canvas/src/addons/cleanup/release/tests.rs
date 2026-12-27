use serde_json::json;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel as Harness;

/// An app with a window and a selected group holding a rectangle and a compound path of two; the
/// group, the rectangle and the compound path.
fn app() -> (VectorcraftApp, NodeId, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
    let (a, p, q) = (rect(10), rect(50), rect(55));
    app.run("select.set", json!({"ids": [p.0, q.0]})).unwrap();
    let holes = NodeId(app.run("object.compoundPath.make", json!({})).unwrap()["id"].as_u64().unwrap());
    app.run("select.set", json!({"ids": [a.0, holes.0]})).unwrap();
    let group = NodeId(app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap());
    (app, group, a, holes)
}

/// The objects directly in the first layer.
fn top(app: &VectorcraftApp) -> Vec<NodeId> {
    app.session.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect()
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn release_all_previews_keyboard_choices_cancels_and_commits_one_step() {
    let (app, group, a, holes) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    let undo = undo_len(&panel.app());
    host::open_item(&mut panel.app(), "Artwork Cleanup", "Release All Containers…");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.text("scope").map(str::to_string)), Some("selection".into()), "opens on the selection");
    assert_eq!(top(&panel.app()).len(), 3, "the preview shows the rectangle and the compound path's two paths");
    // Compound Paths unticked with the keyboard: the compound path stays in the preview.
    panel.focus("Compound Paths");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(host::read(&panel.app(), id, |f| f.bool("compoundPaths")), Some(false));
    assert_eq!(top(&panel.app()), [a, holes], "the group is released and the compound path stays");
    panel.click("Cancel");
    panel.frame();
    assert_eq!(top(&panel.app()), [group], "rolled back");
    assert_eq!(undo_len(&panel.app()), undo);
    host::open_item(&mut panel.app(), "Artwork Cleanup", "Release All Containers…");
    panel.frame();
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    let left = top(&app);
    assert_eq!(left.len(), 3);
    let doc = &app.session.doc().unwrap().doc;
    assert!(left.iter().all(|id| matches!(doc.node(*id).unwrap().kind, NodeKind::Path { .. })), "only paths are left");
}

#[test]
fn release_all_turns_ok_off_with_nothing_to_release_in() {
    let (app, group, ..) = app();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    host::open_item(&mut panel.app(), "Artwork Cleanup", "Release All Containers…");
    panel.frame();
    for label in ["Groups", "Clipping Masks", "Compound Paths"] {
        panel.focus(label);
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        panel.frame();
    }
    assert!(!panel.enabled("OK"), "no kind of container ticked");
    assert_eq!(top(&panel.app()), [group], "nothing previewed");
    panel.focus("Groups");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    assert!(panel.enabled("OK"));
    panel.click("Cancel");
    panel.frame();
    // With nothing selected, it opens on the document, and Selection turns OK off.
    panel.app().run("select.set", json!({"ids": []})).unwrap();
    host::open_item(&mut panel.app(), "Artwork Cleanup", "Release All Containers…");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.text("scope").map(str::to_string)), Some("document".into()));
    assert!(panel.enabled("OK"));
    host::set(&panel.app(), id, "scope", json!("selection"));
    panel.frame();
    assert!(!panel.enabled("OK"), "nothing is selected");
    host::set(&panel.app(), id, "scope", json!("document"));
    panel.frame();
    panel.click("OK");
    panel.frame();
    assert_eq!(top(&panel.app()).len(), 3, "the document's containers are released");
}
