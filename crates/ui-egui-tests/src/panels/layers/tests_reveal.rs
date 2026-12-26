//! The Layers panel's rename, isolation, reveal and thumbnail behaviour, driven through commands, the panel's events
//! and one pass of `show`; nothing here reads painted text.

use craft::layers::ui::filter::FilterObject;
use egui::vec2;
use serde_json::json;
use vectorcraft_engine::{LayersReveal, Session};

use super::*;

include!("../../../../ui-egui/src/tests/support/panels/layers/tests_reveal.rs");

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
