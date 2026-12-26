use craft::ui::dialog::HeldOk;
use serde_json::json;

use super::*;
use crate::VectorcraftApp;

#[test]
fn saved_name_dialogs_paint_the_numbered_labels_in_full() {
    use egui::epaint::Shape;

    for (command, names) in
        [("select.save", ["Selection 1", "Selection 2", "Selection 3"]), ("view.saved.new", ["Saved View 1", "Saved View 2", "Saved View 3"])]
    {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        for name in names {
            app.run(command, json!({"name": name})).unwrap();
        }
        if command == "select.save" {
            crate::dialogs::edit_selection::open(&mut app).unwrap();
        } else {
            crate::dialogs::edit_views::open(&mut app).unwrap();
        }

        let ctx = app.ui_ctx.clone().unwrap();
        let input =
            || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))), ..Default::default() };
        crate::testing::app_frame(&mut app, &ctx, input());
        let frame = crate::testing::app_frame(&mut app, &ctx, input());
        let painted: Vec<String> = crate::tests_labels::painted_shapes(&frame.shapes)
            .into_iter()
            .filter_map(|(shape, transform, clip)| match shape {
                Shape::Text(text) if clip.contains_rect(transform * text.visual_bounding_rect()) => {
                    Some(text.galley.rows.iter().flat_map(|row| row.glyphs.iter().map(|glyph| glyph.chr)).collect())
                }
                _ => None,
            })
            .collect();
        for label in names.into_iter().chain(["Delete"]) {
            assert!(painted.iter().any(|text| text == label), "{command}: expected the full painted label {label:?}");
        }
    }
}

struct SavedFile(std::path::PathBuf);

impl Drop for SavedFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn saved_selection_draft_does_not_edit_a_reverted_drawing() {
    exercise_reverted_draft(false);
}

#[test]
fn saved_views_draft_does_not_edit_a_reverted_drawing() {
    exercise_reverted_draft(true);
}

fn exercise_reverted_draft(is_view: bool) {
    let path = SavedFile(std::env::temp_dir().join(format!("vc-saved-names-revert-{}-{is_view}.vectorcraft", std::process::id())));
    let services = crate::Services {
        read: Some(Box::new(|path: &str| std::fs::read(path).map_err(|e| e.to_string()))),
        write: Some(Box::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), services));
    let add_shape = |app: &mut VectorcraftApp, x| {
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
    };
    let names = |app: &mut VectorcraftApp| {
        if is_view {
            let views = &app.session.active().unwrap().doc.views;
            json!(views.iter().map(|view| &view.name).collect::<Vec<_>>())
        } else {
            app.run("select.savedList", json!({})).unwrap()
        }
    };
    let open = |app: &mut VectorcraftApp| {
        if is_view {
            crate::dialogs::edit_views::open(app).unwrap();
            crate::dialogs::edit_views::KIND
        } else {
            crate::dialogs::edit_selection::open(app).unwrap();
            crate::dialogs::edit_selection::KIND
        }
    };
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    add_shape(&mut app, 10);
    for name in ["Shared", "Spare"] {
        app.run(if is_view { "view.saved.new" } else { "select.save" }, json!({"name": name})).unwrap();
    }
    app.run("file.saveAs", json!({"path": path.0})).unwrap();
    assert!(path.0.is_file());
    add_shape(&mut app, 40);
    let old = app.session.active().unwrap();
    let (document, reverts) = (old.uid, old.reverts);
    let kind = open(&mut app);
    let id = id_of(kind);
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    dialogs.with(|host| {
        host.set_json_field(&ctx, id, "name0", json!("Stale")).unwrap();
        host.set_json_field(&ctx, id, "deleted1", json!(true)).unwrap();
        assert!(!host.confirm_by_id(&ctx, id));
        assert_eq!(host.held_state(id), Some(HeldOk::Waiting));
    });

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let active = app.session.active().unwrap();
    assert_eq!((active.uid, active.reverts), (document, reverts + 1), "Revert preserves the tab's UID");
    assert_eq!(names(&mut app), json!(["Shared", "Spare"]));
    let undo = app.session.active().unwrap().history.undo.len();
    pump(&mut app, &ctx);

    assert_eq!(names(&mut app), json!(["Shared", "Spare"]), "{kind} cannot apply its old draft to the reloaded drawing");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
    assert!(dialogs.with(|host| host.cancel_by_id(&ctx, id)));
    assert_eq!(open(&mut app), kind);
    dialogs.with(|host| {
        host.set_json_field(&ctx, id, "name0", json!("Revised")).unwrap();
        host.confirm_by_id(&ctx, id);
    });
    pump(&mut app, &ctx);
    assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Accepted)));
    assert_eq!(names(&mut app), json!(["Revised", "Spare"]));
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn saved_names_edits_stay_with_their_document() {
    for is_view in [false, true] {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        for size in [100, 200] {
            app.run("file.new", json!({"width": size, "height": size})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            for name in ["Shared", "Spare"] {
                app.run(if is_view { "view.saved.new" } else { "select.save" }, json!({"name": name})).unwrap();
            }
        }
        let names = |app: &mut VectorcraftApp| {
            if is_view {
                let views = &app.session.active().unwrap().doc.views;
                json!(views.iter().map(|view| &view.name).collect::<Vec<_>>())
            } else {
                app.run("select.savedList", json!({})).unwrap()
            }
        };
        let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
        activate(&mut app, 0);
        let kind = if is_view {
            crate::dialogs::edit_views::open(&mut app).unwrap();
            crate::dialogs::edit_views::KIND
        } else {
            crate::dialogs::edit_selection::open(&mut app).unwrap();
            crate::dialogs::edit_selection::KIND
        };
        let id = id_of(kind);
        let ctx = app.ui_ctx.clone().unwrap();
        let host = app.dialogs().unwrap();
        host.with(|h| {
            h.set_json_field(&ctx, id, "name0", json!("Revised")).unwrap();
            h.set_json_field(&ctx, id, "deleted1", json!(true)).unwrap();
            h.confirm_by_id(&ctx, id);
        });

        activate(&mut app, 1);
        let b_undo = app.session.active().unwrap().history.undo.len();
        pump(&mut app, &ctx);
        assert_eq!(names(&mut app), json!(["Shared", "Spare"]), "the destination's saved names stay unchanged for {kind}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), b_undo);
        assert!(matches!(host.with(|h| h.held_state(id)), Some(HeldOk::Refused(_))));

        activate(&mut app, 0);
        let a_undo = app.session.active().unwrap().history.undo.len();
        host.with(|h| h.confirm_by_id(&ctx, id));
        pump(&mut app, &ctx);
        assert!(matches!(host.with(|h| h.held_state(id)), Some(HeldOk::Accepted)));
        assert_eq!(names(&mut app), json!(["Revised"]));
        assert_eq!(app.session.active().unwrap().history.undo.len(), a_undo + 1);
    }
}
