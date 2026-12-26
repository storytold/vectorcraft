use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::menus::Node;

include!("../../../../ui-egui/src/tests/support/canvas/panes/tests.rs");

/// The command items of `nodes`, in order: each one's label, command id and params.
fn commands(nodes: &[Node]) -> Vec<(&str, &str, &serde_json::Value)> {
    nodes
        .iter()
        .filter_map(|n| match n {
            Node::Item(i) => Some((i.label.as_str(), i.command.id.as_str(), &i.command.params)),
            _ => None,
        })
        .collect()
}

#[test]
fn tile_refuses_a_layout_it_does_not_have() {
    let mut app = app_with(3);
    for bad in [json!("5up"), json!("Vertical"), json!(3), json!(null), json!({})] {
        let err = app.run("window.arrange.tile", json!({"layout": bad})).unwrap_err();
        assert_eq!(err, "`layout` must be one of grid, vertical, horizontal, 2up, 3up, 4up, 6up", "{bad}");
        assert!(!app.ui.tiled && app.ui.tile_layout == Layout::Grid, "{bad}: the view stays as it is");
    }
    app.run("window.arrange.tile", json!({"layout": "vertical"})).unwrap();
    assert!(app.run("window.arrange.tile", json!({"layout": "diagonal"})).is_err());
    assert_eq!(app.ui.tile_layout, Layout::Vertical, "a refused layout leaves the tiled one");
    // With one document the layout is still checked, and nothing changes.
    let mut one = app_with(1);
    assert!(one.run("window.arrange.tile", json!({"layout": "7up"})).is_err());
    assert_eq!(one.run("window.arrange.tile", json!({"layout": "2up"})).unwrap(), json!({"tiled": false, "panes": 1, "layout": "grid"}));
}

#[test]
fn the_tile_items_check_the_layout_the_panes_show() {
    let mut app = app_with(3);
    let checked = |app: &VectorcraftApp, layout: Option<&str>| {
        let p = layout.map_or(serde_json::Value::Null, |l| json!({"layout": l}));
        crate::menus::checked(app, "window.arrange.tile", &p)
    };
    assert_eq!(checked(&app, None), Some(false), "not tiled");
    app.run("window.arrange.tile", json!({"layout": "4up"})).unwrap();
    assert_eq!(checked(&app, Some("4up")), Some(true));
    assert_eq!(checked(&app, None), Some(false));
    assert_eq!(checked(&app, Some("2up")), Some(false));
    app.run("window.arrange.tile", json!({})).unwrap();
    assert_eq!(checked(&app, None), Some(true), "Tile is the grid");
    app.run("window.arrange.consolidateAllWindows", json!({})).unwrap();
    assert_eq!(checked(&app, None), Some(false));
    // Window › Arrange lists every layout, after Cascade and before Float in Window.
    let window = crate::menus::menu_tree().into_iter().find(|(t, _)| *t == "Window").map(|(_, items)| items).unwrap();
    let arrange = window
        .into_iter()
        .find_map(|i| match i {
            Node::Submenu { label, children, .. } if label == "Arrange" => Some(children),
            _ => None,
        })
        .unwrap();
    let labels: Vec<&str> = commands(&arrange).into_iter().map(|(l, ..)| l).collect();
    assert_eq!(
        labels,
        [
            "Cascade",
            "Tile",
            "Tile All Vertically",
            "Tile All Horizontally",
            "2-Up Layout",
            "3-Up Layout",
            "4-Up Layout",
            "6-Up Layout",
            "Float in Window",
            "Float All in Windows",
            "Consolidate All Windows"
        ]
    );
    // Each item's params run, as the menu sends them.
    for (_, id, p) in commands(&arrange) {
        if id == "window.arrange.tile" {
            let p = if p.is_null() { json!({}) } else { p.clone() };
            assert!(app.run(id, p.clone()).is_ok(), "{p}");
        }
    }
}
