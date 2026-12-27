//! The Layers panel's rename, isolation, reveal and thumbnail behaviour, driven through commands, the panel's events
//! and one pass of `show`; nothing here reads painted text.

use craft::layers::ui::filter::FilterObject;
use egui::vec2;
use serde_json::json;
use vectorcraft_engine::{LayersReveal, Session};

use super::tests::{nested, rows_of, undo_len};
use super::*;

include!("../../../../ui-egui/src/tests/support/panels/layers/tests_reveal.rs");

/// In isolation mode the rows outside the isolated art are no longer highlighted.
#[test]
fn isolation_drops_highlights_outside_the_isolated_art() {
    let (mut app, [_, sub, _, b, _, c]) = nested();
    let ctx = crate::testing::ui_context();
    app.session.execute("layer.highlight", &json!({"ids": [c.0, b.0], "mode": "set"})).unwrap();
    app.session.execute("object.isolate", &json!({"id": sub.0})).unwrap();
    pass(&mut app, &ctx);
    assert_eq!(rows_of(&app), [b], "the rectangle on Layer 1, outside the sublayer, is let go");
}

/// In isolation mode, with no row highlighted, Delete Selection and the trash do not delete the current layer when it is
/// outside the isolated art, where the panel does not list it.
#[test]
fn isolation_keeps_delete_to_the_rows_listed() {
    let (mut app, [layer, sub, g, b, a, c]) = nested();
    app.session.execute("object.isolate", &json!({"id": g.0})).unwrap();
    let st = app.session.active_mut().unwrap();
    st.layer_rows = vec![c];
    let current = st.current_layer().unwrap();
    assert!([layer, sub].contains(&current), "the current layer holds the isolated group");
    let err = app.run("ui.layerDelete", json!({})).unwrap_err();
    assert!(err.contains("the object is outside the isolated group"), "{err}");
    let doc = &app.session.active().unwrap().doc;
    assert!([layer, sub, g, b, a, c].iter().all(|id| doc.node(*id).is_some()), "nothing was deleted");
    app.session.active_mut().unwrap().layer_rows = vec![b];
    app.run("ui.layerDelete", json!({})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(b).is_none(), "a highlighted row inside the isolated group is deleted");
    assert!(doc.node(a).is_some() && doc.node(c).is_some());
}

/// OK in Delete Selection's question deletes nothing when isolation mode started while it asked and a row it asked
/// about is outside the isolated art, and rows given outside it, as rows dropped on the trash are, are not deleted
/// either.
#[test]
fn isolation_keeps_a_confirmed_delete_to_the_rows_listed() {
    let (mut app, [_, sub, g, _, a, c]) = nested();
    let uid = app.session.active().unwrap().uid;
    app.session.active_mut().unwrap().layer_rows = vec![sub];
    assert!(app.run("ui.layerDelete", json!({})).unwrap().is_null(), "it asks first");
    app.session.execute("object.isolate", &json!({"id": g.0})).unwrap();
    let ok = json!({"ids": [sub.0], "doc": uid, "confirmed": true});
    let err = app.run("ui.layerDelete", ok.clone()).unwrap_err();
    assert!(err.contains("the object is outside the isolated group"), "{err}");
    assert!(app.session.active().unwrap().doc.node(sub).is_some(), "nothing was deleted");
    let err = app.run("ui.layerDelete", json!({"ids": [c.0]})).unwrap_err();
    assert!(err.contains("the object is outside the isolated group"), "{err}");
    assert!(app.session.active().unwrap().doc.node(c).is_some(), "the rectangle outside the group stays");
    // OK with no rows given deletes the highlighted rows the panel lists, inside the sublayer.
    app.session.execute("object.isolate", &json!({"id": sub.0})).unwrap();
    app.session.active_mut().unwrap().layer_rows = vec![a, c];
    app.run("ui.layerDelete", json!({"doc": uid, "confirmed": true})).unwrap();
    let doc = &app.session.active().unwrap().doc;
    assert!(doc.node(a).is_none() && doc.node(c).is_some(), "only the row inside the sublayer is deleted");
    app.session.execute("object.exitIsolation", &json!({"all": true})).unwrap();
    app.run("ui.layerDelete", ok).unwrap();
    assert!(app.session.active().unwrap().doc.node(sub).is_none());
}

#[test]
fn delete_selection_approval_does_not_remove_restored_layer_art() {
    let (app, [_, sub, _, _, art, _]) = nested();
    let mut app = crate::testing::windowed(app);
    let file = std::env::temp_dir().join(format!("vectorcraft-layer-delete-revert-{}.vectorcraft", std::process::id()));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": file.to_string_lossy()})).unwrap();
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);

    app.run("layer.setProps", json!({"id": sub.0, "name": "Edited sublayer"})).unwrap();
    assert!(app.run("ui.layerDelete", json!({"ids": [sub.0]})).unwrap().is_null());
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let _ = std::fs::remove_file(file);
    let st = app.session.active().unwrap();
    assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
    assert_eq!(st.doc.node(sub).unwrap().name.as_deref(), Some("Sub"));
    assert!(st.doc.node(art).is_some());
    let undo = undo_len(&app);

    let confirm = craft::ui::dialog::dialog_id(crate::dialogs::confirm::KIND);
    crate::tests::picks::answer_dialog(&mut app, confirm, &[], true);
    let st = app.session.active().unwrap();
    assert!(st.doc.node(sub).is_some() && st.doc.node(art).is_some(), "old approval cannot delete restored artwork");
    assert_eq!(undo_len(&app), undo);
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");

    assert!(app.run("ui.layerDelete", json!({"ids": [sub.0]})).unwrap().is_null());
    crate::tests::picks::answer_dialog(&mut app, confirm, &[], true);
    let st = app.session.active().unwrap();
    assert!(st.doc.node(sub).is_none() && st.doc.node(art).is_none(), "a fresh confirmation still deletes the requested layer");
}

/// A document put in isolation mode opens its isolated row at once, and showing the documents again opens nothing.
#[test]
fn isolation_opens_the_isolated_row_of_each_document() {
    let (mut app, [_, _, g, ..]) = nested();
    let ctx = crate::testing::ui_context();
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    pass(&mut app, &ctx);
    app.session.execute("document.activate", &json!({"index": 0})).unwrap();
    app.session.active_mut().unwrap().layers_open.set(g, false);
    app.session.execute("object.isolate", &json!({"id": g.0})).unwrap();
    assert!(is_open(&app, g), "the isolated group's row opens with the isolation");
    app.session.active_mut().unwrap().layers_open.set(g, false);
    app.session.execute("document.activate", &json!({"index": 1})).unwrap();
    pass(&mut app, &ctx);
    app.session.execute("document.activate", &json!({"index": 0})).unwrap();
    pass(&mut app, &ctx);
    assert!(!is_open(&app, g), "a row closed in isolation mode stays closed");
}

/// Locate Layer or Locate Object run again on the row it already highlighted reveals that row again, once per Locate.
#[test]
fn a_repeated_locate_reveals_the_row_it_already_highlighted() {
    let (mut app, [layer, sub, g, b, _, _]) = nested();
    let ctx = crate::testing::ui_context();
    app.session.execute("select.set", &json!({"ids": [b.0]})).unwrap();

    options(&mut app).layers_only = true;
    app.session.execute("layer.locate", &json!({"layersOnly": true})).unwrap();
    assert_eq!(reveal_of(&app), Some(LayersReveal::Row(sub)));
    pass(&mut app, &ctx);
    assert_eq!(rows_of(&app), vec![sub]);
    app.session.active_mut().unwrap().layers_open.set(layer, false);
    app.session.execute("layer.locate", &json!({"layersOnly": true})).unwrap();
    assert_eq!(reveal_of(&app), Some(LayersReveal::Row(sub)), "the highlighted row is asked for again");
    pass(&mut app, &ctx);
    assert!(is_open(&app, layer), "the layer around the sublayer opens again");
    app.session.active_mut().unwrap().layers_open.set(layer, false);
    pass(&mut app, &ctx);
    assert!(!is_open(&app, layer), "a pass without a Locate opens nothing");

    options(&mut app).layers_only = false;
    app.session.execute("layer.locate", &json!({})).unwrap();
    pass(&mut app, &ctx);
    assert_eq!(rows_of(&app), vec![b]);
    for id in [sub, g] {
        app.session.active_mut().unwrap().layers_open.set(id, false);
    }
    app.session.execute("layer.locate", &json!({})).unwrap();
    assert_eq!(reveal_of(&app), Some(LayersReveal::Row(b)));
    pass(&mut app, &ctx);
    assert!(is_open(&app, layer) && is_open(&app, sub) && is_open(&app, g), "the layers and group around the object open again");
    assert_eq!(rows_of(&app), vec![b]);
}

/// Without Locate Selected Objects (the default), an object selected outside the panel leaves the open rows as they
/// were; the request is taken and ignored. (The scroll offset is the framework panel's.)
#[test]
fn without_the_option_a_selection_leaves_the_rows_and_the_scroll_as_they_were() {
    let (mut app, layer, paths) = groups_of_one(500);
    let ctx = crate::testing::ui_context();
    pass(&mut app, &ctx);
    app.session.execute("select.set", &json!({"ids": [paths[0].0]})).unwrap();
    assert_eq!(reveal_of(&app), Some(LayersReveal::Selected(paths[0])));
    for _ in 0..2 {
        pass(&mut app, &ctx);
    }
    assert_eq!(reveal_of(&app), None, "the pass took the request");
    let group = parent(&app, paths[0]).unwrap();
    assert!(is_open(&app, layer) && !is_open(&app, group));
}

/// With Locate Selected Objects on, art selected outside the panel in another layer is located as the art, not as its
/// active layer. (The scroll offset is the framework panel's.)
#[test]
fn with_the_option_the_located_object_is_revealed_instead_of_its_active_layer() {
    let (mut app, layer, paths) = groups_of_one(500);
    options(&mut app).locate_selected = true;
    app.session.execute("layer.new", &json!({})).unwrap();
    assert_ne!(app.session.active().unwrap().current_layer(), Some(layer));
    let ctx = crate::testing::ui_context();
    pass(&mut app, &ctx);
    app.session.execute("select.set", &json!({"ids": [paths[0].0]})).unwrap();
    assert_eq!(app.session.active().unwrap().current_layer(), Some(layer), "the path's layer is the active one");
    assert_eq!(reveal_of(&app), Some(LayersReveal::Selected(paths[0])), "the art, not the layer");
    for _ in 0..4 {
        pass(&mut app, &ctx);
    }
    assert!(is_open(&app, parent(&app, paths[0]).unwrap()), "the group opens");
}

/// With Locate Selected Objects on, art selected outside the panel that Show Layers Only or the filter leaves without a
/// row opens nothing, so its group stays closed once the panel lists every row again. Art the filter keeps has its
/// group opened.
#[test]
fn with_the_option_art_the_panel_does_not_list_opens_nothing() {
    let (mut app, _, paths) = groups_of_one(500);
    options(&mut app).locate_selected = true;
    let ctx = crate::testing::ui_context();
    let open = |app: &VectorcraftApp, i: usize| is_open(app, parent(app, paths[i]).unwrap());
    let locate = |app: &mut VectorcraftApp, i: usize| {
        app.session.execute("select.set", &json!({"ids": [paths[i].0]})).unwrap();
        for _ in 0..4 {
            pass(app, &ctx);
        }
    };
    pass(&mut app, &ctx);
    options(&mut app).layers_only = true;
    locate(&mut app, 0);
    options(&mut app).layers_only = false;
    pass(&mut app, &ctx);
    assert!(!open(&app, 0), "Show Layers Only: the group stays closed");
    // The panel's filter, of the one type it offers (Objects).
    app.ui.layers_ui.filter = LayersUi::default().filter;
    app.ui.layers_ui.filter.objects = vec![FilterObject::Text];
    locate(&mut app, 1);
    assert!(!open(&app, 1), "a filter that leaves the path out: the group stays closed");
    app.ui.layers_ui.filter.objects = vec![FilterObject::Paths];
    locate(&mut app, 2);
    assert!(open(&app, 2), "a filter that keeps the path: the group opens");
}
