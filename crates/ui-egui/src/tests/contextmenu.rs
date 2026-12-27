//! The canvas context menu: right-click selects the object under the pointer and lists what
//! applies to the selection.

use craft_geom::Point;
use egui::{Event, PointerButton, Pos2, Rect, vec2};
use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, canvas, menus};

include!("../tests/support/tests/contextmenu.rs");

#[test]
fn a_selected_graph_offers_data() {
    let mut app = crate::testing::windowed(app());
    let data_entry = |app: &VectorcraftApp| menus::context_entries(app).into_iter().find(|entry| entry.label == "Data…");
    let ordinary = rect(&mut app, 0.0, 0.0);
    app.run("select.set", json!({"ids": [ordinary.0]})).unwrap();
    assert!(data_entry(&app).is_none());

    let graph = app.run("graph.create", json!({"type": "column", "x": 20, "y": 20, "width": 200, "height": 120, "csv": ",a,b\nQ1,1,2"})).unwrap();
    let graph = NodeId(graph["id"].as_u64().unwrap());
    let child = app.session.active().unwrap().doc.node(graph).unwrap().children().unwrap()[0].id;
    for selected in [graph, child] {
        app.run("select.set", json!({"ids": [selected.0]})).unwrap();
        let entry = data_entry(&app).expect("a graph or its member has a Data action");
        assert!(entry.enabled);
        assert_eq!(entry.command.as_deref(), Some("graph.setData"));
    }
    let entry = data_entry(&app).unwrap();
    menus::invoke(&mut app, entry.command.as_deref().unwrap(), entry.params);
    assert!(app.dialogs().unwrap().with(|host| host.is_open::<crate::dialogs::graph_data::GraphDataDialog>()));

    app.run("select.none", json!({})).unwrap();
    assert!(data_entry(&app).is_none());
}

/// With the Artboard tool, Shift+F10 opens the menu for the selected artboard, at it, and selects no other artboard;
/// the menu's Paste would put artboards on it.
#[test]
fn shift_f10_with_the_artboard_tool_keeps_the_selected_artboard() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100, "artboards": 3})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    crate::menus::invoke(&mut app, "view.fitAll", json!({}));
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![]);
    }
    let boards: Vec<craft_geom::Rect> = app.session.active().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let centre = view_centre(&app);
    let away = boards.iter().position(|r| !r.contains(centre)).unwrap();
    app.select_tool("artboard");
    // A click on the artboard selects it and gives the canvas the focus.
    let c = boards[away].center();
    let p = screen(&app, c.x, c.y);
    click(&mut app, &ctx, p, PointerButton::Primary);
    assert_eq!(crate::panels::artboards::picked(&app, boards.len()), [away]);
    menu_key(&mut app, &ctx, egui::Key::F10, egui::Modifiers::SHIFT);
    assert_eq!(crate::panels::artboards::picked(&app, boards.len()), [away], "a key request keeps the selected artboard");
    let at = app.ui.context_menu_at.expect("the menu is open");
    let on_board = Rect::from_two_pos(screen(&app, boards[away].x0, boards[away].y0), screen(&app, boards[away].x1, boards[away].y1));
    assert!(on_board.contains(at), "the menu opens at the selected artboard: {at:?} in {on_board:?}");
    let pasted_at = app.ui.context_artboards.as_ref().map(|f| f.at).expect("the menu's artboard facts");
    assert!(boards[away].contains(pasted_at), "{pasted_at:?} on {:?}", boards[away]);
}
