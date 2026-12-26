//! #1212: real ruler gestures and position fields share the document's zero point.

use egui::{Event, Key, PointerButton, Pos2, Rect, Ui, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::{NodeId, Unit};
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, chrome, panels};

include!("../../../ui-egui/src/tests/support/tests/ruler_origin.rs");

#[test]
fn ruler_origin_position_fields_show_relative_values_and_edit_absolute_positions() {
    for draw in [panels::properties::show as fn(&mut VectorcraftApp, &mut Ui), panels::transform::show, chrome::control_bar] {
        for (label, arrow) in [("X", (1.0, 0.0)), ("Y", (0.0, 1.0))] {
            let mut app = app();
            let id = NodeId(app.run("shape.rectangle", json!({"x": 100, "y": 50, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
            app.run("document.setRulerOrigin", json!({"x": 120, "y": 50})).unwrap();
            let ctx = context();
            frame(&mut app, &ctx, vec![], draw);
            let texts = frame(&mut app, &ctx, vec![], draw);
            assert!(shown(&texts, 20.0) >= 2, "{texts:?}");
            let label = texts.iter().find(|(t, _)| t == label).unwrap().1;
            let at = pos2(label.right() + 40.0, label.center().y);
            frame(&mut app, &ctx, vec![Event::PointerMoved(at), press(at, true)], draw);
            frame(&mut app, &ctx, vec![press(at, false)], draw);
            frame(&mut app, &ctx, vec![key(Key::ArrowUp)], draw);
            let bounds = app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
            assert_eq!((bounds.x0, bounds.y0), (100.0 + arrow.0, 50.0 + arrow.1));
            assert_eq!((bounds.width(), bounds.height()), (80.0, 40.0));
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(app.session.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0, 100.0);
        }
    }
}

#[test]
fn ruler_origin_artboard_fields_preserve_the_absolute_reference_point() {
    for draw in [panels::properties::show as fn(&mut VectorcraftApp, &mut Ui), panels::transform::show] {
        for label in ["X", "Y"] {
            let mut app = app();
            app.run("document.setRulerOrigin", json!({"x": 120, "y": 50})).unwrap();
            app.select_tool("artboard");
            let ctx = context();
            frame(&mut app, &ctx, vec![], draw);
            let texts = frame(&mut app, &ctx, vec![], draw);
            let label_rect = texts.iter().find(|(t, _)| t == label).unwrap().1;
            let at = pos2(label_rect.right() + 40.0, label_rect.center().y);
            frame(&mut app, &ctx, vec![Event::PointerMoved(at), press(at, true)], draw);
            frame(&mut app, &ctx, vec![press(at, false)], draw);
            frame(&mut app, &ctx, vec![key(Key::ArrowUp)], draw);
            let ab = app.session.doc().unwrap().doc.artboards[0].rect;
            assert_eq!((ab.x0, ab.y0), if label == "X" { (1.0, 0.0) } else { (0.0, 1.0) });
            assert_eq!((ab.width(), ab.height()), (400.0, 300.0));
        }
    }
}

#[test]
fn change_to_global_rulers_menu_item_toggles_and_names_the_other_mode() {
    let (mut app, _) = two_boards();
    assert_eq!(crate::menus::dynamic_label(&app, "view.globalRulers", "Change to Global Rulers"), "Change to Global Rulers");
    app.run("view.globalRulers", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.rulers, vectorcraft_doc::RulerMode::Global);
    assert_eq!(crate::menus::dynamic_label(&app, "view.globalRulers", "Change to Global Rulers"), "Change to Artboard Rulers");
    app.run("view.globalRulers", json!({})).unwrap();
    assert_eq!(app.session.doc().unwrap().doc.rulers, vectorcraft_doc::RulerMode::Artboard);
}

/// #2849: View › Rulers › Show Video Rulers shows the rulers in video pixels (what they read is
/// `canvas::rulers::tests`). The item then reads Hide Video Rulers, which puts the rulers back in
/// points from the ruler origin, and hiding the rulers names the item Show Video Rulers again.
#[test]
fn show_video_rulers_command_state_follows_the_rulers() {
    let (mut app, _) = two_boards();
    app.ui.view.rulers = false;
    let label = |app: &VectorcraftApp| crate::menus::dynamic_label(app, "view.videoRulers", "Show Video Rulers");
    assert_eq!(label(&app), "Show Video Rulers");
    assert_eq!(app.run("view.videoRulers", json!({})).unwrap(), json!(true));
    assert!(app.ui.view.rulers && app.ui.view.video_rulers, "the rulers show");
    assert_eq!(label(&app), "Hide Video Rulers");
    assert_eq!(app.run("view.videoRulers", json!({})).unwrap(), json!(false));
    assert!(app.ui.view.rulers && !app.ui.view.video_rulers, "the rulers stay");
    assert_eq!(label(&app), "Show Video Rulers");
    app.run("view.videoRulers", json!({})).unwrap();
    app.run("view.rulers", json!({})).unwrap();
    assert_eq!(label(&app), "Show Video Rulers", "hidden with Show Rulers, the item offers to show them again");
}
